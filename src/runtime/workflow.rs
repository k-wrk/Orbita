use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use mlua::{
    Function, Lua, LuaSerdeExt, RegistryKey, Result as LuaResult, Table, UserData, UserDataMethods,
    Value,
};
use rusqlite::{Connection, params};

use crate::runtime::context::{now_unix_secs, parse_duration_secs};
use crate::runtime::stdlib::RuntimeContext;

const SUSPEND_MARKER: &str = "__ORBITA_WF_SUSPEND__";

static RUN_COUNTER: AtomicU64 = AtomicU64::new(1);

fn next_run_id() -> String {
    let ts = now_unix_secs();
    let seq = RUN_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("wf_{ts}_{seq}")
}

struct WorkflowStore {
    conn: Mutex<Connection>,
    defs: RwLock<HashMap<String, RegistryKey>>,
}

impl WorkflowStore {
    fn open(path: &str) -> Result<Self, String> {
        if path != ":memory:" {
            if let Some(parent) = Path::new(path).parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = std::fs::create_dir_all(parent);
                }
            }
        }
        let conn =
            Connection::open(path).map_err(|e| format!("ob:workflow open('{path}'): {e}"))?;
        conn.execute_batch(
            r#"
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA busy_timeout = 5000;

            CREATE TABLE IF NOT EXISTS _orbita_workflows (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                input TEXT NOT NULL,
                status TEXT NOT NULL,
                wake_at INTEGER,
                waiting_event TEXT,
                output TEXT,
                error TEXT,
                attempts INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS _orbita_workflow_steps (
                run_id TEXT NOT NULL,
                step_key TEXT NOT NULL,
                result TEXT NOT NULL,
                completed_at INTEGER NOT NULL,
                PRIMARY KEY (run_id, step_key)
            );

            CREATE TABLE IF NOT EXISTS _orbita_workflow_signals (
                run_id TEXT NOT NULL,
                event TEXT NOT NULL,
                payload TEXT NOT NULL,
                received_at INTEGER NOT NULL,
                PRIMARY KEY (run_id, event)
            );

            CREATE INDEX IF NOT EXISTS idx_orbita_wf_poll
                ON _orbita_workflows(status, wake_at);
            "#,
        )
        .map_err(|e| format!("ob:workflow schema: {e}"))?;

        Ok(Self {
            conn: Mutex::new(conn),
            defs: RwLock::new(HashMap::new()),
        })
    }

    fn get_step(&self, run_id: &str, step_key: &str) -> Result<Option<String>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare_cached(
                "SELECT result FROM _orbita_workflow_steps WHERE run_id = ?1 AND step_key = ?2",
            )
            .map_err(|e| e.to_string())?;
        match stmt.query_row(params![run_id, step_key], |r| r.get::<_, String>(0)) {
            Ok(v) => Ok(Some(v)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn save_step(&self, run_id: &str, step_key: &str, result_json: &str) -> Result<(), String> {
        let now = now_unix_secs() as i64;
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO _orbita_workflow_steps (run_id, step_key, result, completed_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(run_id, step_key) DO UPDATE SET result = excluded.result, completed_at = excluded.completed_at",
            params![run_id, step_key, result_json, now],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn get_signal(&self, run_id: &str, event: &str) -> Result<Option<String>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare_cached(
                "SELECT payload FROM _orbita_workflow_signals WHERE run_id = ?1 AND event = ?2",
            )
            .map_err(|e| e.to_string())?;
        match stmt.query_row(params![run_id, event], |r| r.get::<_, String>(0)) {
            Ok(v) => Ok(Some(v)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn set_workflow_state(
        &self,
        run_id: &str,
        status: &str,
        wake_at: Option<i64>,
        waiting_event: Option<&str>,
        output: Option<&str>,
        error: Option<&str>,
    ) -> Result<(), String> {
        let now = now_unix_secs() as i64;
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE _orbita_workflows
             SET status = ?1, wake_at = ?2, waiting_event = ?3, output = ?4, error = ?5, updated_at = ?6
             WHERE id = ?7",
            params![status, wake_at, waiting_event, output, error, now, run_id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }
}

struct WorkflowRunHandle {
    run_id: String,
    store: Arc<WorkflowStore>,
    sleep_seq: AtomicU64,
}

impl UserData for WorkflowRunHandle {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("id", |_, this, ()| Ok(this.run_id.clone()));

        // run:step(key, fn, opts?) -> memoized result
        methods.add_method(
            "step",
            |lua, this, (key, func, opts): (String, Function, Option<Table>)| {
                if let Some(saved_json) = this
                    .store
                    .get_step(&this.run_id, &key)
                    .map_err(mlua::Error::RuntimeError)?
                {
                    let parsed: serde_json::Value =
                        serde_json::from_str(&saved_json).unwrap_or(serde_json::Value::Null);
                    return lua.to_value(&parsed);
                }

                let retries = opts
                    .as_ref()
                    .and_then(|o| o.get::<usize>("retries").ok())
                    .unwrap_or(0);

                let mut last_err = None;
                for attempt in 0..=retries {
                    match func.call::<Value>(()) {
                        Ok(val) => {
                            let serialized = serde_json::to_string(&val).map_err(|e| {
                                mlua::Error::RuntimeError(format!(
                                    "workflow step '{key}' json: {e}"
                                ))
                            })?;
                            this.store
                                .save_step(&this.run_id, &key, &serialized)
                                .map_err(mlua::Error::RuntimeError)?;
                            return Ok(val);
                        }
                        Err(e) => {
                            last_err = Some(e);
                            if attempt < retries {
                                std::thread::sleep(std::time::Duration::from_millis(
                                    50 * (1u64 << attempt.min(5)),
                                ));
                            }
                        }
                    }
                }
                Err(last_err.unwrap_or_else(|| mlua::Error::RuntimeError("step failed".into())))
            },
        );

        // run:sleep(duration_str_or_secs)
        methods.add_method("sleep", |_, this, dur: Value| {
            let secs = match dur {
                Value::String(s) => {
                    parse_duration_secs(&s.to_str()?).map_err(mlua::Error::RuntimeError)?
                }
                Value::Integer(n) if n >= 0 => n as u64,
                Value::Number(n) if n >= 0.0 => n as u64,
                _ => {
                    return Err(mlua::Error::RuntimeError(
                        "run:sleep expects duration string (e.g. '3d', '10m') or seconds".into(),
                    ));
                }
            };

            let seq = this.sleep_seq.fetch_add(1, Ordering::Relaxed);
            let step_key = format!("__sleep_{seq}");
            let now = now_unix_secs() as i64;

            if let Some(saved) = this
                .store
                .get_step(&this.run_id, &step_key)
                .map_err(mlua::Error::RuntimeError)?
            {
                if saved == "\"done\"" {
                    return Ok(true);
                }
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&saved) {
                    if let Some(wake_at) = v.get("wake_at").and_then(|x| x.as_i64()) {
                        if now >= wake_at {
                            this.store
                                .save_step(&this.run_id, &step_key, "\"done\"")
                                .map_err(mlua::Error::RuntimeError)?;
                            return Ok(true);
                        }
                        this.store
                            .set_workflow_state(
                                &this.run_id,
                                "sleeping",
                                Some(wake_at),
                                None,
                                None,
                                None,
                            )
                            .map_err(mlua::Error::RuntimeError)?;
                        return Err(mlua::Error::RuntimeError(format!(
                            "{SUSPEND_MARKER}:sleeping"
                        )));
                    }
                }
            }

            if secs == 0 {
                this.store
                    .save_step(&this.run_id, &step_key, "\"done\"")
                    .map_err(mlua::Error::RuntimeError)?;
                return Ok(true);
            }

            let wake_at = now + secs as i64;
            let meta = format!("{{\"wake_at\":{wake_at}}}");
            this.store
                .save_step(&this.run_id, &step_key, &meta)
                .map_err(mlua::Error::RuntimeError)?;
            this.store
                .set_workflow_state(&this.run_id, "sleeping", Some(wake_at), None, None, None)
                .map_err(mlua::Error::RuntimeError)?;
            Err(mlua::Error::RuntimeError(format!(
                "{SUSPEND_MARKER}:sleeping"
            )))
        });

        // run:wait(event, opts?) -> payload
        methods.add_method(
            "wait",
            |lua, this, (event, opts): (String, Option<Table>)| {
                if let Some(payload_json) = this
                    .store
                    .get_signal(&this.run_id, &event)
                    .map_err(mlua::Error::RuntimeError)?
                {
                    let parsed: serde_json::Value =
                        serde_json::from_str(&payload_json).unwrap_or(serde_json::Value::Null);
                    return lua.to_value(&parsed);
                }

                let timeout_secs: Option<u64> =
                    opts.as_ref()
                        .and_then(|o| match o.get::<Value>("timeout").ok()? {
                            Value::String(s) => {
                                s.to_str().ok().and_then(|x| parse_duration_secs(&x).ok())
                            }
                            Value::Integer(n) if n > 0 => Some(n as u64),
                            Value::Number(n) if n > 0.0 => Some(n as u64),
                            _ => None,
                        });

                let now = now_unix_secs() as i64;
                let wait_key = format!("__wait_{event}");
                let deadline = if let Some(saved) = this
                    .store
                    .get_step(&this.run_id, &wait_key)
                    .map_err(mlua::Error::RuntimeError)?
                {
                    serde_json::from_str::<serde_json::Value>(&saved)
                        .ok()
                        .and_then(|v| v.get("deadline").and_then(|d| d.as_i64()))
                } else if let Some(ts) = timeout_secs {
                    let dl = now + ts as i64;
                    let _ = this.store.save_step(
                        &this.run_id,
                        &wait_key,
                        &format!("{{\"deadline\":{dl}}}"),
                    );
                    Some(dl)
                } else {
                    None
                };

                if let Some(dl) = deadline {
                    if now >= dl {
                        let default_nil = opts
                            .as_ref()
                            .and_then(|o| o.get::<bool>("default_nil").ok())
                            .unwrap_or(false);
                        if default_nil {
                            return Ok(Value::Nil);
                        }
                        return Err(mlua::Error::RuntimeError(format!(
                            "workflow wait('{event}') timed out"
                        )));
                    }
                }

                this.store
                    .set_workflow_state(&this.run_id, "waiting", deadline, Some(&event), None, None)
                    .map_err(mlua::Error::RuntimeError)?;
                Err(mlua::Error::RuntimeError(format!(
                    "{SUSPEND_MARKER}:waiting"
                )))
            },
        );
    }
}

fn execute_run(lua: &Lua, store: &Arc<WorkflowStore>, run_id: &str) -> LuaResult<String> {
    let (name, input_json): (String, String) = {
        let conn = store
            .conn
            .lock()
            .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
        conn.query_row(
            "SELECT name, input FROM _orbita_workflows WHERE id = ?1",
            params![run_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|e| mlua::Error::RuntimeError(format!("workflow '{run_id}' not found: {e}")))?
    };

    let func: Function = {
        let defs = store.defs.read().unwrap();
        let key = defs.get(&name).ok_or_else(|| {
            mlua::Error::RuntimeError(format!("workflow '{name}' is not defined"))
        })?;
        lua.registry_value(key)?
    };

    let input_val = serde_json::from_str::<serde_json::Value>(&input_json)
        .ok()
        .and_then(|v| lua.to_value(&v).ok())
        .unwrap_or(Value::Nil);

    let handle = lua.create_userdata(WorkflowRunHandle {
        run_id: run_id.to_string(),
        store: store.clone(),
        sleep_seq: AtomicU64::new(0),
    })?;

    match func.call::<Value>((handle, input_val)) {
        Ok(out_val) => {
            let out_json = serde_json::to_string(&out_val).unwrap_or_else(|_| "null".into());
            store
                .set_workflow_state(run_id, "completed", None, None, Some(&out_json), None)
                .map_err(mlua::Error::RuntimeError)?;
            Ok("completed".into())
        }
        Err(e) => {
            let msg = e.to_string();
            if msg.contains(SUSPEND_MARKER) {
                let st = if msg.contains(":waiting") {
                    "waiting"
                } else {
                    "sleeping"
                };
                return Ok(st.into());
            }
            store
                .set_workflow_state(run_id, "failed", None, None, None, Some(&msg))
                .map_err(mlua::Error::RuntimeError)?;
            Ok("failed".into())
        }
    }
}

fn default_workflow_db(ctx: &RuntimeContext) -> String {
    if let Ok(p) = std::env::var("ORBITA_DB") {
        if !p.is_empty() {
            return p;
        }
    }
    let candidate = ctx.project_dir.join("storage/app.db");
    if ctx.permissions.check_write(&candidate).is_ok() {
        candidate.to_string_lossy().to_string()
    } else {
        ":memory:".into()
    }
}

pub fn build_workflow_module(lua: &Lua, ctx: RuntimeContext) -> LuaResult<Table> {
    let store_holder: Arc<RwLock<Option<Arc<WorkflowStore>>>> = Arc::new(RwLock::new(None));
    let default_path = default_workflow_db(&ctx);

    let ensure_store = {
        let holder = store_holder.clone();
        let default_path = default_path.clone();
        move || -> LuaResult<Arc<WorkflowStore>> {
            if let Some(s) = holder.read().unwrap().as_ref() {
                return Ok(s.clone());
            }
            let s =
                Arc::new(WorkflowStore::open(&default_path).map_err(mlua::Error::RuntimeError)?);
            *holder.write().unwrap() = Some(s.clone());
            Ok(s)
        }
    };

    let t = lua.create_table()?;

    // workflow.configure(db_path)
    {
        let holder = store_holder.clone();
        t.set(
            "configure",
            lua.create_function(move |_, db_path: String| {
                let s = Arc::new(WorkflowStore::open(&db_path).map_err(mlua::Error::RuntimeError)?);
                *holder.write().unwrap() = Some(s);
                Ok(true)
            })?,
        )?;
    }

    // workflow.define(name, fn(run, input))
    {
        let get_store = ensure_store.clone();
        t.set(
            "define",
            lua.create_function(move |lua, (name, func): (String, Function)| {
                let s = get_store()?;
                let key = lua.create_registry_value(func)?;
                s.defs.write().unwrap().insert(name, key);
                Ok(true)
            })?,
        )?;
    }

    // workflow.start(name, input?, opts?) -> run_id
    {
        let get_store = ensure_store.clone();
        t.set(
            "start",
            lua.create_function(
                move |lua, (name, input, opts): (String, Option<Value>, Option<Table>)| {
                    let s = get_store()?;
                    let run_id = opts
                        .as_ref()
                        .and_then(|o| o.get::<String>("id").ok())
                        .unwrap_or_else(next_run_id);
                    let run_now = opts
                        .as_ref()
                        .and_then(|o| o.get::<bool>("run_now").ok())
                        .unwrap_or(true);
                    let input_json = serde_json::to_string(&input.unwrap_or(Value::Nil))
                        .unwrap_or_else(|_| "null".into());
                    let now = now_unix_secs() as i64;
                    {
                        let conn = s
                            .conn
                            .lock()
                            .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                        conn.execute(
                            "INSERT INTO _orbita_workflows (id, name, input, status, created_at, updated_at)
                             VALUES (?1, ?2, ?3, 'running', ?4, ?4)",
                            params![run_id, name, input_json, now],
                        )
                        .map_err(|e| mlua::Error::RuntimeError(format!("workflow.start: {e}")))?;
                    }
                    if run_now {
                        let _ = execute_run(lua, &s, &run_id)?;
                    }
                    Ok(run_id)
                },
            )?,
        )?;
    }

    // workflow.signal(run_id, event, payload?, opts?) -> status
    {
        let get_store = ensure_store.clone();
        t.set(
            "signal",
            lua.create_function(
                move |lua,
                      (run_id, event, payload, opts): (
                          String,
                          String,
                          Option<Value>,
                          Option<Table>,
                      )| {
                    let s = get_store()?;
                    let payload_json = serde_json::to_string(&payload.unwrap_or(Value::Nil))
                        .unwrap_or_else(|_| "null".into());
                    let now = now_unix_secs() as i64;
                    {
                        let conn = s
                            .conn
                            .lock()
                            .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                        conn.execute(
                            "INSERT INTO _orbita_workflow_signals (run_id, event, payload, received_at)
                             VALUES (?1, ?2, ?3, ?4)
                             ON CONFLICT(run_id, event) DO UPDATE SET payload = excluded.payload, received_at = excluded.received_at",
                            params![run_id, event, payload_json, now],
                        )
                        .map_err(|e| mlua::Error::RuntimeError(format!("workflow.signal: {e}")))?;
                        conn.execute(
                            "UPDATE _orbita_workflows SET status = 'running', waiting_event = NULL, wake_at = NULL, updated_at = ?1 WHERE id = ?2",
                            params![now, run_id],
                        )
                        .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                    }
                    let run_now = opts
                        .as_ref()
                        .and_then(|o| o.get::<bool>("run_now").ok())
                        .unwrap_or(true);
                    if run_now {
                        execute_run(lua, &s, &run_id)
                    } else {
                        Ok("running".into())
                    }
                },
            )?,
        )?;
    }

    // workflow.resume(run_id) -> status
    {
        let get_store = ensure_store.clone();
        t.set(
            "resume",
            lua.create_function(move |lua, run_id: String| {
                let s = get_store()?;
                execute_run(lua, &s, &run_id)
            })?,
        )?;
    }

    // workflow.tick(limit?) -> processed_count
    {
        let get_store = ensure_store.clone();
        t.set(
            "tick",
            lua.create_function(move |lua, limit: Option<usize>| {
                let s = get_store()?;
                let lim = limit.unwrap_or(50).clamp(1, 500) as i64;
                let now = now_unix_secs() as i64;
                let due_ids: Vec<String> = {
                    let conn = s
                        .conn
                        .lock()
                        .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                    let mut stmt = conn
                        .prepare_cached(
                            "SELECT id FROM _orbita_workflows
                             WHERE status = 'running'
                                OR (status IN ('sleeping', 'waiting') AND wake_at IS NOT NULL AND wake_at <= ?1)
                             ORDER BY updated_at ASC
                             LIMIT ?2",
                        )
                        .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                    let rows = stmt
                        .query_map(params![now, lim], |r| r.get::<_, String>(0))
                        .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                    rows.flatten().collect()
                };
                let mut count = 0usize;
                for id in due_ids {
                    let _ = execute_run(lua, &s, &id)?;
                    count += 1;
                }
                Ok(count)
            })?,
        )?;
    }

    // workflow.status(run_id) -> table
    {
        let get_store = ensure_store.clone();
        t.set(
            "status",
            lua.create_function(move |lua, run_id: String| {
                let s = get_store()?;
                let conn = s
                    .conn
                    .lock()
                    .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                let row: (String, String, Option<i64>, Option<String>, Option<String>, Option<String>) = conn
                    .query_row(
                        "SELECT name, status, wake_at, waiting_event, output, error FROM _orbita_workflows WHERE id = ?1",
                        params![run_id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
                    )
                    .map_err(|e| mlua::Error::RuntimeError(format!("workflow.status('{run_id}'): {e}")))?;

                let mut step_stmt = conn
                    .prepare("SELECT step_key FROM _orbita_workflow_steps WHERE run_id = ?1 ORDER BY completed_at ASC")
                    .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                let steps: Vec<String> = step_stmt
                    .query_map(params![run_id], |r| r.get::<_, String>(0))
                    .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?
                    .flatten()
                    .filter(|k| !k.starts_with("__"))
                    .collect();

                let out = lua.create_table()?;
                out.set("id", run_id)?;
                out.set("name", row.0)?;
                out.set("status", row.1)?;
                if let Some(w) = row.2 {
                    out.set("wake_at", w)?;
                }
                if let Some(ev) = row.3 {
                    out.set("waiting_event", ev)?;
                }
                if let Some(o) = row.4 {
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&o) {
                        out.set("output", lua.to_value(&v)?)?;
                    }
                }
                if let Some(err) = row.5 {
                    out.set("error", err)?;
                }
                let steps_tbl = lua.create_table()?;
                for (i, st) in steps.into_iter().enumerate() {
                    steps_tbl.set(i + 1, st)?;
                }
                out.set("steps", steps_tbl)?;
                Ok(out)
            })?,
        )?;
    }

    Ok(t)
}
