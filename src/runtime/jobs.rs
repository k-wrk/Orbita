use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mlua::{
    Function, Lua, LuaSerdeExt, Result as LuaResult, Table, UserData, UserDataMethods, Value,
};
use rusqlite::{Connection, params};

use crate::runtime::stdlib::RuntimeContext;

// ============================================================================
// `ob:queue` — SQLite-backed Persistent Job Queue (Solid Queue / Laravel style)
// ============================================================================

#[derive(Clone, Debug)]
struct FakeJobRecord {
    id: i64,
    queue: String,
    job_type: String,
    payload: serde_json::Value,
}

static FAKE_QUEUE: OnceLock<Mutex<Option<Vec<FakeJobRecord>>>> = OnceLock::new();

fn fake_queue_store() -> &'static Mutex<Option<Vec<FakeJobRecord>>> {
    FAKE_QUEUE.get_or_init(|| Mutex::new(None))
}

struct JobQueue {
    conn: Arc<Mutex<Connection>>,
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn init_queue_schema(conn: &Connection) -> LuaResult<()> {
    conn.execute_batch(
        r#"
        PRAGMA journal_mode = WAL;
        PRAGMA synchronous = NORMAL;
        PRAGMA busy_timeout = 5000;
        CREATE TABLE IF NOT EXISTS _orbita_jobs (
            id          INTEGER PRIMARY KEY AUTOINCREMENT,
            queue       TEXT NOT NULL DEFAULT 'default',
            job_type    TEXT NOT NULL,
            payload     TEXT NOT NULL,
            status      TEXT NOT NULL DEFAULT 'pending',
            attempts    INTEGER NOT NULL DEFAULT 0,
            max_retries INTEGER NOT NULL DEFAULT 3,
            run_at      INTEGER NOT NULL,
            last_error  TEXT,
            created_at  INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_orbita_jobs_poll
            ON _orbita_jobs (queue, status, run_at, id);
        "#,
    )
    .map_err(|e| mlua::Error::RuntimeError(format!("ob:queue schema init: {e}")))
}

impl UserData for JobQueue {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        // q:push(job_type, payload, opts?) -> job_id
        methods.add_method(
            "push",
            |_, this, (job_type, payload, opts): (String, Value, Option<Table>)| {
                let queue_name = opts
                    .as_ref()
                    .and_then(|o| o.get::<String>("queue").ok())
                    .unwrap_or_else(|| "default".to_string());
                let delay = opts
                    .as_ref()
                    .and_then(|o| o.get::<i64>("delay").ok())
                    .unwrap_or(0)
                    .max(0);
                let max_retries = opts
                    .as_ref()
                    .and_then(|o| o.get::<i64>("max_retries").ok())
                    .unwrap_or(3)
                    .max(0);
                let payload_json = serde_json::to_string(&payload)
                    .map_err(|e| mlua::Error::RuntimeError(format!("ob:queue payload json: {e}")))?;

                if let Ok(mut fake_guard) = fake_queue_store().lock()
                    && let Some(records) = fake_guard.as_mut() {
                        let id = (records.len() as i64) + 1;
                        let parsed = serde_json::from_str(&payload_json).unwrap_or(serde_json::Value::Null);
                        records.push(FakeJobRecord {
                            id,
                            queue: queue_name,
                            job_type,
                            payload: parsed,
                        });
                        return Ok(id);
                    }

                let now = now_secs();
                let run_at = now + delay;

                let guard = this
                    .conn
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("ob:queue lock poisoned".into()))?;
                guard
                    .execute(
                        "INSERT INTO _orbita_jobs (queue, job_type, payload, status, attempts, max_retries, run_at, created_at)
                         VALUES (?1, ?2, ?3, 'pending', 0, ?4, ?5, ?6)",
                        params![queue_name, job_type, payload_json, max_retries, run_at, now],
                    )
                    .map_err(|e| mlua::Error::RuntimeError(format!("ob:queue push: {e}")))?;
                Ok(guard.last_insert_rowid())
            },
        );

        // q:process_once(handlers_tbl, opts?) -> processed_count
        methods.add_method(
            "process_once",
            |lua, this, (handlers, opts): (Table, Option<Table>)| {
                let queue_name = opts
                    .as_ref()
                    .and_then(|o| o.get::<String>("queue").ok())
                    .unwrap_or_else(|| "default".to_string());
                let batch = opts
                    .as_ref()
                    .and_then(|o| o.get::<usize>("limit").ok())
                    .unwrap_or(10)
                    .clamp(1, 500);

                let now = now_secs();
                let jobs: Vec<(i64, String, String, i64, i64)> = {
                    let guard = this
                        .conn
                        .lock()
                        .map_err(|_| mlua::Error::RuntimeError("ob:queue lock poisoned".into()))?;
                    let mut stmt = guard
                        .prepare_cached(
                            "SELECT id, job_type, payload, attempts, max_retries
                             FROM _orbita_jobs
                             WHERE queue = ?1 AND status = 'pending' AND run_at <= ?2
                             ORDER BY id ASC
                             LIMIT ?3",
                        )
                        .map_err(|e| mlua::Error::RuntimeError(format!("ob:queue poll: {e}")))?;
                    let rows = stmt
                        .query_map(params![queue_name, now, batch as i64], |r| {
                            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                        })
                        .map_err(|e| mlua::Error::RuntimeError(format!("ob:queue poll: {e}")))?;
                    let mut out = Vec::new();
                    for item in rows.flatten() {
                        out.push(item);
                    }
                    for (id, _, _, _, _) in &out {
                        let _ = guard.execute(
                            "UPDATE _orbita_jobs SET status = 'running', attempts = attempts + 1 WHERE id = ?1",
                            params![id],
                        );
                    }
                    out
                };

                let mut processed = 0usize;
                for (id, job_type, payload_json, prev_attempts, max_retries) in jobs {
                    let handler: Option<Function> = handlers.get(job_type.as_str()).ok();
                    let payload_val = serde_json::from_str::<serde_json::Value>(&payload_json)
                        .ok()
                        .and_then(|v| lua.to_value(&v).ok())
                        .unwrap_or(Value::Nil);

                    let call_res = match handler {
                        Some(func) => func.call::<Value>(payload_val),
                        None => Err(mlua::Error::RuntimeError(format!(
                            "no handler registered for job '{job_type}'"
                        ))),
                    };

                    let guard = this
                        .conn
                        .lock()
                        .map_err(|_| mlua::Error::RuntimeError("ob:queue lock poisoned".into()))?;
                    match call_res {
                        Ok(_) => {
                            let _ = guard.execute(
                                "UPDATE _orbita_jobs SET status = 'done', last_error = NULL WHERE id = ?1",
                                params![id],
                            );
                            processed += 1;
                        }
                        Err(e) => {
                            let attempts = prev_attempts + 1;
                            if attempts <= max_retries {
                                let backoff = 2_i64.pow((attempts as u32).min(8));
                                let next_run = now_secs() + backoff;
                                let _ = guard.execute(
                                    "UPDATE _orbita_jobs SET status = 'pending', run_at = ?1, last_error = ?2 WHERE id = ?3",
                                    params![next_run, e.to_string(), id],
                                );
                            } else {
                                let _ = guard.execute(
                                    "UPDATE _orbita_jobs SET status = 'failed', last_error = ?1 WHERE id = ?2",
                                    params![e.to_string(), id],
                                );
                            }
                        }
                    }
                }
                Ok(processed)
            },
        );

        // q:stats(queue_name?) -> { pending, running, done, failed }
        methods.add_method("stats", |lua, this, queue_name: Option<String>| {
            let q = queue_name.unwrap_or_else(|| "default".to_string());
            let guard = this
                .conn
                .lock()
                .map_err(|_| mlua::Error::RuntimeError("ob:queue lock poisoned".into()))?;
            let tbl = lua.create_table()?;
            for status in ["pending", "running", "done", "failed"] {
                let count: i64 = guard
                    .query_row(
                        "SELECT COUNT(*) FROM _orbita_jobs WHERE queue = ?1 AND status = ?2",
                        params![q, status],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);
                tbl.set(status, count)?;
            }
            Ok(tbl)
        });
    }
}

pub fn build_queue_module(lua: &Lua, ctx: RuntimeContext) -> LuaResult<Table> {
    let t = lua.create_table()?;
    let perms = ctx.permissions.clone();
    let project_dir = ctx.project_dir.clone();

    t.set(
        "open",
        lua.create_function(move |lua, path: Option<String>| {
            let target = match path {
                Some(p) => p,
                None => crate::config::AppConfig::load(&project_dir).database.path,
            };
            let conn = if target == ":memory:" {
                Connection::open_in_memory()
            } else {
                let p = Path::new(&target);
                perms
                    .check_read(p)
                    .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                perms
                    .check_write(p)
                    .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                if let Some(parent) = p.parent()
                    && !parent.as_os_str().is_empty()
                {
                    let _ = std::fs::create_dir_all(parent);
                }
                Connection::open(p)
            }
            .map_err(|e| mlua::Error::RuntimeError(format!("ob:queue open('{target}'): {e}")))?;

            init_queue_schema(&conn)?;
            let shared = Arc::new(Mutex::new(conn));
            let probe = shared.clone();
            crate::runtime::health::register("queue", move || {
                let c = probe
                    .lock()
                    .map_err(|_| "queue lock poisoned".to_string())?;
                c.query_row("SELECT 1", [], |_| Ok(()))
                    .map_err(|e| e.to_string())
            });
            lua.create_userdata(JobQueue { conn: shared })
        })?,
    )?;

    // queue.fake() — intercepta pushes em memória para testes in-process
    t.set(
        "fake",
        lua.create_function(|_, ()| {
            let mut g = fake_queue_store().lock().unwrap();
            *g = Some(Vec::new());
            Ok(true)
        })?,
    )?;

    t.set(
        "restore",
        lua.create_function(|_, ()| {
            let mut g = fake_queue_store().lock().unwrap();
            *g = None;
            Ok(true)
        })?,
    )?;

    t.set(
        "pushed",
        lua.create_function(|lua, job_type_filter: Option<String>| {
            let g = fake_queue_store().lock().unwrap();
            let out = lua.create_table()?;
            if let Some(records) = g.as_ref() {
                let mut idx = 1usize;
                for rec in records {
                    if let Some(ref filter) = job_type_filter
                        && &rec.job_type != filter
                    {
                        continue;
                    }
                    let row = lua.create_table()?;
                    row.set("id", rec.id)?;
                    row.set("queue", rec.queue.as_str())?;
                    row.set("job_type", rec.job_type.as_str())?;
                    row.set("payload", lua.to_value(&rec.payload)?)?;
                    out.set(idx, row)?;
                    idx += 1;
                }
            }
            Ok(out)
        })?,
    )?;

    t.set(
        "assert_pushed",
        lua.create_function(|_, (job_type, expected_count): (String, Option<usize>)| {
            let g = fake_queue_store().lock().unwrap();
            let Some(records) = g.as_ref() else {
                return Err(mlua::Error::RuntimeError(
                    "queue.assert_pushed: call queue.fake() first".into(),
                ));
            };
            let count = records.iter().filter(|r| r.job_type == job_type).count();
            match expected_count {
                Some(exp) if count != exp => Err(mlua::Error::RuntimeError(format!(
                    "queue.assert_pushed('{job_type}'): expected {exp} job(s), found {count}"
                ))),
                None if count == 0 => Err(mlua::Error::RuntimeError(format!(
                    "queue.assert_pushed('{job_type}'): expected at least 1 job, found 0"
                ))),
                _ => Ok(true),
            }
        })?,
    )?;

    Ok(t)
}

// ============================================================================
// `ob:cron` — In-process Async Scheduler
// ============================================================================

pub fn build_cron_module(lua: &Lua) -> LuaResult<Table> {
    let t = lua.create_table()?;

    // cron.every(seconds, fn, opts?) — runs `fn()` periodically on the Tokio runtime
    // opts = { max_runs = N, immediate = true }
    t.set(
        "every",
        lua.create_function(|_, (secs, func, opts): (f64, Function, Option<Table>)| {
            let interval_ms = (secs.max(0.01) * 1000.0) as u64;
            let max_runs = opts.as_ref().and_then(|o| o.get::<usize>("max_runs").ok());
            let immediate = opts
                .as_ref()
                .and_then(|o| o.get::<bool>("immediate").ok())
                .unwrap_or(false);

            tokio::spawn(async move {
                let mut runs = 0usize;
                if immediate {
                    if let Err(e) = func.call_async::<Value>(()).await {
                        eprintln!("[ob:cron] job error: {e}");
                    }
                    runs += 1;
                    if max_runs.is_some_and(|m| runs >= m) {
                        return;
                    }
                }
                let mut ticker = tokio::time::interval(Duration::from_millis(interval_ms));
                ticker.tick().await; // consume initial immediate tick
                loop {
                    ticker.tick().await;
                    if let Err(e) = func.call_async::<Value>(()).await {
                        eprintln!("[ob:cron] job error: {e}");
                    }
                    runs += 1;
                    if max_runs.is_some_and(|m| runs >= m) {
                        break;
                    }
                }
            });

            Ok(true)
        })?,
    )?;

    // cron.sleep(seconds) — async non-blocking sleep
    t.set(
        "sleep",
        lua.create_async_function(|_, secs: f64| async move {
            let ms = (secs.max(0.0) * 1000.0) as u64;
            tokio::time::sleep(Duration::from_millis(ms)).await;
            Ok(())
        })?,
    )?;

    Ok(t)
}

#[cfg(test)]
mod tests {
    use crate::permissions::Permissions;
    use crate::runtime::OrbRuntime;

    #[tokio::test]
    async fn queue_push_process_retry_and_stats() {
        let rt = OrbRuntime::new(
            std::path::PathBuf::from("."),
            Permissions::allow_all(),
            None,
            vec![],
        )
        .unwrap();

        rt.eval_source(
            r#"
            local queue = require("ob:queue")
            local q = queue.open(":memory:")

            local id1 = q:push("send_email", { to = "ana@orbita.dev" })
            local id2 = q:push("fail_job", { x = 1 }, { max_retries = 0 })
            assert(id1 >= 1 and id2 > id1)

            local sent = 0
            local processed = q:process_once({
                send_email = function(payload)
                    assert(payload.to == "ana@orbita.dev")
                    sent = sent + 1
                end,
                fail_job = function()
                    error("boom")
                end,
            })
            assert(processed == 1)
            assert(sent == 1)

            local st = q:stats()
            assert(st.done == 1)
            assert(st.failed == 1)
            assert(st.pending == 0)
            "#,
            "@queue_test",
        )
        .await
        .unwrap();
    }
}
