//! The `database` driver: jobs live in the application's own database (SQLite, PostgreSQL or
//! MySQL). A job dispatched inside `db:transaction(...)` is committed or rolled back with the
//! data around it.
//!
//! A job is claimed with one conditional `UPDATE ... WHERE id = ? AND <still ready>`. Exactly one
//! worker sees `1 row changed`, on every engine, so no job is handed to two workers. The claim
//! also writes a `reservation` token and a lease (`reserved_until`); `ack`, `release` and `fail`
//! only act while the token still matches, so a worker whose lease ran out cannot overwrite the
//! worker that took the job over.

use std::sync::Arc;

use mlua::{Lua, Result as LuaResult, Table, Value};

use super::driver::{Capabilities, Driver, JobStatus, PushOutcome, QueueStats, Store};
use super::job::{Job, JobId, now_ms};
use crate::runtime::db::DbDialect;
use crate::runtime::db::SqlAccess;
use rusqlite::types::Value as SqlValue;

pub const JOBS: &str = "_orbita_queue_jobs";

pub struct DatabaseDriver {
    db: SqlAccess,
    store: Arc<DatabaseStore>,
}

/// Locks and counters in `_orbita_queue_locks`.
pub struct DatabaseStore {
    db: SqlAccess,
}

fn rt(what: &str, e: impl std::fmt::Display) -> mlua::Error {
    mlua::Error::RuntimeError(format!("ob:queue {what}: {e}"))
}

fn text(s: &str) -> SqlValue {
    SqlValue::Text(s.to_string())
}

fn opt_text(s: &Option<String>) -> SqlValue {
    match s {
        Some(s) => SqlValue::Text(s.clone()),
        None => SqlValue::Null,
    }
}

fn int(n: i64) -> SqlValue {
    SqlValue::Integer(n)
}

/// DDL for `dialect`. Created with `IF NOT EXISTS`, so running it again is harmless.
pub fn schema_sql(dialect: DbDialect) -> Vec<String> {
    let (id, short, long) = match dialect {
        DbDialect::Sqlite => ("INTEGER PRIMARY KEY AUTOINCREMENT", "TEXT", "TEXT"),
        DbDialect::Postgres => ("BIGSERIAL PRIMARY KEY", "VARCHAR(190)", "TEXT"),
        DbDialect::Mysql => (
            "BIGINT AUTO_INCREMENT PRIMARY KEY",
            "VARCHAR(190)",
            "LONGTEXT",
        ),
    };
    let mut out = vec![format!(
        "CREATE TABLE IF NOT EXISTS {JOBS} (
            id {id},
            queue {short} NOT NULL,
            name {short} NOT NULL,
            payload {long} NOT NULL,
            status {short} NOT NULL,
            attempts INTEGER NOT NULL DEFAULT 0,
            tries INTEGER NOT NULL DEFAULT 3,
            backoff {short},
            timeout INTEGER NOT NULL DEFAULT 60,
            available_at BIGINT NOT NULL,
            reserved_until BIGINT,
            reservation {short},
            unique_key {short},
            unique_until BIGINT,
            chain {long},
            on_failure {short},
            context {long},
            result {long},
            last_error {long},
            created_at BIGINT NOT NULL,
            started_at BIGINT,
            finished_at BIGINT
        )"
    )];
    // MySQL has no `CREATE INDEX IF NOT EXISTS`: the index is part of the table there.
    if dialect == DbDialect::Mysql {
        out[0] = out[0].replacen(
            "finished_at BIGINT\n        )",
            "finished_at BIGINT,\n            INDEX idx_orbita_queue_ready (queue, status, available_at, id)\n        )",
            1,
        );
    } else {
        out.push(format!(
            "CREATE INDEX IF NOT EXISTS idx_orbita_queue_ready ON {JOBS} (queue, status, available_at, id)"
        ));
    }
    let key = if dialect == DbDialect::Sqlite {
        "TEXT"
    } else {
        "VARCHAR(190)"
    };
    out.push(format!(
        "CREATE TABLE IF NOT EXISTS {LOCKS} (lock_key {key} PRIMARY KEY, expires_at BIGINT NOT NULL, n INTEGER NOT NULL DEFAULT 1)"
    ));
    let pk = if dialect == DbDialect::Sqlite {
        "TEXT"
    } else {
        "VARCHAR(190)"
    };
    out.push(format!(
        "CREATE TABLE IF NOT EXISTS {STATE} (queue {pk} PRIMARY KEY, paused INTEGER NOT NULL DEFAULT 0)"
    ));
    out
}

impl DatabaseDriver {
    pub fn open(db: SqlAccess) -> LuaResult<Self> {
        for sql in schema_sql(db.dialect()) {
            db.exec(&sql, &[]).map_err(|e| rt("schema", e))?;
        }
        Ok(Self {
            store: Arc::new(DatabaseStore { db: db.clone() }),
            db,
        })
    }

    fn row_to_job(row: &Table) -> LuaResult<Job> {
        let s = |k: &str| -> LuaResult<Option<String>> {
            Ok(match row.get::<Value>(k)? {
                Value::String(v) => Some(v.to_str()?.to_string()),
                _ => None,
            })
        };
        let n = |k: &str| -> LuaResult<i64> {
            Ok(match row.get::<Value>(k)? {
                Value::Integer(i) => i64::from(i),
                Value::Number(f) => f as i64,
                _ => 0,
            })
        };
        let backoff = s("backoff")?
            .map(|b| b.split(',').filter_map(|p| p.trim().parse().ok()).collect())
            .unwrap_or_default();
        Ok(Job {
            id: Some(JobId::Int(n("id")?)),
            name: s("name")?.unwrap_or_default(),
            queue: s("queue")?.unwrap_or_default(),
            payload: s("payload")?.unwrap_or_else(|| "null".into()),
            attempts: n("attempts")? as u32,
            tries: n("tries")? as u32,
            backoff,
            timeout: n("timeout")? as u64,
            available_at: n("available_at")?,
            unique_key: s("unique_key")?,
            unique_for: None,
            chain: s("chain")?,
            on_failure: s("on_failure")?,
            context: s("context")?,
            created_at: n("created_at")?,
            reservation: s("reservation")?,
        })
    }

    fn row_status(r: &Table) -> LuaResult<JobStatus> {
        let job = Self::row_to_job(r)?;
        let opt_i = |k: &str| -> LuaResult<Option<i64>> {
            Ok(match r.get::<Value>(k)? {
                Value::Integer(i) => Some(i64::from(i)),
                Value::Number(f) => Some(f as i64),
                _ => None,
            })
        };
        let opt_s = |k: &str| -> LuaResult<Option<String>> {
            Ok(match r.get::<Value>(k)? {
                Value::String(s) => Some(s.to_str()?.to_string()),
                _ => None,
            })
        };
        Ok(JobStatus {
            id: job.id.unwrap_or(JobId::Int(0)),
            name: job.name,
            queue: job.queue,
            status: opt_s("status")?.unwrap_or_default(),
            attempts: job.attempts,
            tries: job.tries,
            created_at: job.created_at,
            started_at: opt_i("started_at")?,
            finished_at: opt_i("finished_at")?,
            last_error: opt_s("last_error")?,
            result: opt_s("result")?,
        })
    }

    fn id_of(job: &Job) -> LuaResult<i64> {
        match &job.id {
            Some(JobId::Int(n)) => Ok(*n),
            _ => Err(rt("job", "has no database id")),
        }
    }

    fn finish(&self, job: &Job, sql: &str, mut params: Vec<SqlValue>) -> LuaResult<()> {
        params.push(int(Self::id_of(job)?));
        params.push(opt_text(&job.reservation));
        let n = self.db.exec(sql, &params)?;
        if n == 0 {
            // The lease ran out and another worker took the job: its outcome wins.
            return Err(rt(
                "lease",
                format!(
                    "job {} is no longer reserved by this worker (its lease expired)",
                    Self::id_of(job)?
                ),
            ));
        }
        Ok(())
    }
}

impl Driver for DatabaseDriver {
    fn name(&self) -> &str {
        "database"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            delay: true,
            unique: true,
            status: true,
            stats: true,
            failed: true,
            prune: true,
            pause: true,
            leases: true,
            delay_max: None,
        }
    }

    fn transactional(&self) -> bool {
        true
    }

    fn store(&self) -> Option<Arc<dyn Store>> {
        Some(self.store.clone())
    }

    fn requeue(&self, _lua: &Lua, job: &Job, delay_secs: u64) -> LuaResult<()> {
        self.finish(
            job,
            &format!(
                "UPDATE {JOBS} SET status = 'pending', attempts = attempts - 1, available_at = ?,
                    reservation = NULL, reserved_until = NULL
                 WHERE id = ? AND status = 'running' AND reservation = ?"
            ),
            vec![int(now_ms() + (delay_secs as i64) * 1000)],
        )
    }

    fn push(&self, _lua: &Lua, job: &Job) -> LuaResult<PushOutcome> {
        let backoff = job
            .backoff
            .iter()
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let id = self.db.insert_id(
            &format!(
                "INSERT INTO {JOBS} (queue, name, payload, status, attempts, tries, backoff, timeout,
                    available_at, unique_key, chain, on_failure, context, created_at)
                 VALUES (?, ?, ?, 'pending', 0, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
            ),
            &[
                text(&job.queue),
                text(&job.name),
                text(&job.payload),
                int(i64::from(job.tries)),
                if backoff.is_empty() { SqlValue::Null } else { text(&backoff) },
                int(job.timeout as i64),
                int(job.available_at),
                opt_text(&job.unique_key),
                opt_text(&job.chain),
                opt_text(&job.on_failure),
                opt_text(&job.context),
                int(job.created_at),
            ],
            "id",
        )?;
        Ok(PushOutcome::Pushed(JobId::Int(id)))
    }

    fn reserve(
        &self,
        lua: &Lua,
        queues: &[String],
        limit: usize,
        lease_secs: Option<u64>,
    ) -> LuaResult<Vec<Job>> {
        if queues.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let now = now_ms();
        // A job whose lease ran out on its last attempt is failed, never delivered again.
        self.db.exec(
            &format!(
                "UPDATE {JOBS} SET status = 'failed', finished_at = ?,
                    last_error = 'lease expired on the last attempt', reservation = NULL
                 WHERE status = 'running' AND reserved_until < ? AND attempts >= tries"
            ),
            &[int(now), int(now)],
        )?;

        let ready = "((status = 'pending' AND available_at <= ?) OR (status = 'running' AND reserved_until < ?))";
        // Milliseconds added to "now": the caller's lease, or the job's own timeout + 30 s.
        let lease = match lease_secs {
            Some(s) => (s * 1000).to_string(),
            None => "(timeout + 30) * 1000".to_string(),
        };
        // PostgreSQL types a bare `? + 60000` as int4; milliseconds since the epoch need a cast.
        let big = match self.db.dialect() {
            DbDialect::Postgres => "CAST(? AS BIGINT)",
            DbDialect::Mysql => "CAST(? AS SIGNED)",
            DbDialect::Sqlite => "?",
        };
        let mut out = Vec::new();
        // Highest-priority queue first: ask queue by queue so the order is the caller's.
        for q in queues {
            if out.len() >= limit {
                break;
            }
            let paused = self.db.query(
                lua,
                &format!("SELECT paused FROM {STATE} WHERE queue = ?"),
                &[text(q)],
            );
            if let Ok(rows) = paused
                && rows.raw_len() > 0
            {
                continue;
            }
            let want = limit - out.len();
            let rows = self.db.query(
                lua,
                &format!(
                    "SELECT id FROM {JOBS} WHERE queue = ? AND {ready} ORDER BY available_at, id LIMIT {want}"
                ),
                &[text(q), int(now), int(now)],
            )?;
            for i in 1..=rows.raw_len() {
                let Value::Table(r) = rows.raw_get::<Value>(i)? else {
                    continue;
                };
                let id = match r.get::<Value>("id")? {
                    Value::Integer(n) => i64::from(n),
                    Value::Number(n) => n as i64,
                    _ => continue,
                };
                let token = crate::runtime::request_id::generate();
                let claimed = self.db.exec(
                    &format!(
                        "UPDATE {JOBS} SET status = 'running', attempts = attempts + 1,
                            reservation = ?, reserved_until = {big} + {lease}, started_at = ?
                         WHERE id = ? AND {ready} AND attempts < tries"
                    ),
                    &[
                        text(&token),
                        int(now),
                        int(now),
                        int(id),
                        int(now),
                        int(now),
                    ],
                )?;
                if claimed == 1 {
                    let full = self.db.query(
                        lua,
                        &format!("SELECT * FROM {JOBS} WHERE id = ?"),
                        &[int(id)],
                    )?;
                    if let Value::Table(row) = full.raw_get::<Value>(1)? {
                        out.push(Self::row_to_job(&row)?);
                    }
                }
            }
        }
        Ok(out)
    }

    fn ack(&self, _lua: &Lua, job: &Job, result: Option<&str>) -> LuaResult<()> {
        self.finish(
            job,
            &format!(
                "UPDATE {JOBS} SET status = 'done', finished_at = ?, result = ?, reservation = NULL,
                    reserved_until = NULL, last_error = NULL
                 WHERE id = ? AND status = 'running' AND reservation = ?"
            ),
            vec![int(now_ms()), result.map_or(SqlValue::Null, text)],
        )
    }

    fn release(&self, _lua: &Lua, job: &Job, delay_secs: u64, error: &str) -> LuaResult<()> {
        self.finish(
            job,
            &format!(
                "UPDATE {JOBS} SET status = 'pending', available_at = ?, last_error = ?,
                    reservation = NULL, reserved_until = NULL
                 WHERE id = ? AND status = 'running' AND reservation = ?"
            ),
            vec![int(now_ms() + (delay_secs as i64) * 1000), text(error)],
        )
    }

    fn fail(&self, _lua: &Lua, job: &Job, error: &str) -> LuaResult<()> {
        self.finish(
            job,
            &format!(
                "UPDATE {JOBS} SET status = 'failed', finished_at = ?, last_error = ?,
                    reservation = NULL, reserved_until = NULL
                 WHERE id = ? AND status = 'running' AND reservation = ?"
            ),
            vec![int(now_ms()), text(error)],
        )
    }

    fn stats(&self, lua: &Lua, queue: Option<&str>) -> LuaResult<QueueStats> {
        let (filter, params) = match queue {
            Some(q) => ("WHERE queue = ?", vec![text(q)]),
            None => ("", vec![]),
        };
        let rows = self.db.query(
            lua,
            &format!("SELECT status, COUNT(*) AS n FROM {JOBS} {filter} GROUP BY status"),
            &params,
        )?;
        let mut st = QueueStats::default();
        for i in 1..=rows.raw_len() {
            let Value::Table(r) = rows.raw_get::<Value>(i)? else {
                continue;
            };
            let n = match r.get::<Value>("n")? {
                Value::Integer(n) => i64::from(n),
                Value::Number(n) => n as i64,
                _ => 0,
            };
            if let Value::String(s) = r.get::<Value>("status")? {
                match s.to_str()?.as_ref() {
                    "pending" => st.pending = n,
                    "running" => st.running = n,
                    "done" => st.done = n,
                    "failed" => st.failed = n,
                    _ => {}
                }
            }
        }
        let now = now_ms();
        let mut sql = format!(
            "SELECT MIN(available_at) AS oldest FROM {JOBS} WHERE status = 'pending' AND available_at <= ?"
        );
        let mut p = vec![int(now)];
        if let Some(q) = queue {
            sql.push_str(" AND queue = ?");
            p.push(text(q));
        }
        if let Value::Table(r) = self.db.query(lua, &sql, &p)?.raw_get::<Value>(1)?
            && let Value::Integer(_) | Value::Number(_) = r.get::<Value>("oldest")?
        {
            let oldest = match r.get::<Value>("oldest")? {
                Value::Integer(n) => i64::from(n),
                Value::Number(n) => n as i64,
                _ => now,
            };
            st.oldest_age = ((now - oldest) / 1000).max(0);
        }
        Ok(st)
    }

    fn status(&self, lua: &Lua, id: &JobId) -> LuaResult<Option<JobStatus>> {
        let JobId::Int(n) = id else {
            return Ok(None);
        };
        let rows = self.db.query(
            lua,
            &format!("SELECT * FROM {JOBS} WHERE id = ?"),
            &[int(*n)],
        )?;
        match rows.raw_get::<Value>(1)? {
            Value::Table(r) => Ok(Some(Self::row_status(&r)?)),
            _ => Ok(None),
        }
    }

    fn failed(&self, lua: &Lua, limit: usize) -> LuaResult<Vec<JobStatus>> {
        let rows = self.db.query(
            lua,
            &format!(
                "SELECT * FROM {JOBS} WHERE status = 'failed' ORDER BY finished_at DESC, id DESC LIMIT {}",
                limit.clamp(1, 1000)
            ),
            &[],
        )?;
        let mut out = Vec::new();
        for i in 1..=rows.raw_len() {
            if let Value::Table(r) = rows.raw_get::<Value>(i)? {
                out.push(Self::row_status(&r)?);
            }
        }
        Ok(out)
    }

    fn retry(&self, _lua: &Lua, id: Option<&JobId>) -> LuaResult<usize> {
        let mut sql = format!(
            "UPDATE {JOBS} SET status = 'pending', attempts = 0, available_at = ?, finished_at = NULL,
                reservation = NULL, reserved_until = NULL
             WHERE status = 'failed'"
        );
        let mut params = vec![int(now_ms())];
        if let Some(JobId::Int(n)) = id {
            sql.push_str(" AND id = ?");
            params.push(int(*n));
        }
        self.db.exec(&sql, &params)
    }

    fn forget(&self, _lua: &Lua, id: &JobId) -> LuaResult<bool> {
        let JobId::Int(n) = id else {
            return Ok(false);
        };
        Ok(self.db.exec(
            &format!("DELETE FROM {JOBS} WHERE id = ? AND status = 'failed'"),
            &[int(*n)],
        )? > 0)
    }

    fn flush(&self, _lua: &Lua) -> LuaResult<usize> {
        self.db
            .exec(&format!("DELETE FROM {JOBS} WHERE status = 'failed'"), &[])
    }

    fn prune(&self, _lua: &Lua, done_before: i64, failed_before: i64) -> LuaResult<usize> {
        let done = self.db.exec(
            &format!("DELETE FROM {JOBS} WHERE status = 'done' AND finished_at < ?"),
            &[int(done_before)],
        )?;
        let failed = self.db.exec(
            &format!("DELETE FROM {JOBS} WHERE status = 'failed' AND finished_at < ?"),
            &[int(failed_before)],
        )?;
        Ok(done + failed)
    }

    // A paused queue is a row in the state table; resuming deletes it.
    fn set_paused(&self, _lua: &Lua, queue: &str, paused: bool) -> LuaResult<()> {
        self.db.exec(
            &format!("DELETE FROM {STATE} WHERE queue = ?"),
            &[text(queue)],
        )?;
        if paused {
            self.db.exec(
                &format!("INSERT INTO {STATE} (queue, paused) VALUES (?, 1)"),
                &[text(queue)],
            )?;
        }
        Ok(())
    }

    #[cfg(test)]
    fn reset_for_tests(&self, _lua: &Lua) -> LuaResult<()> {
        self.db.exec(&format!("DELETE FROM {JOBS}"), &[])?;
        self.db.exec(&format!("DELETE FROM {STATE}"), &[])?;
        self.db.exec(&format!("DELETE FROM {LOCKS}"), &[])?;
        Ok(())
    }

    fn paused(&self, lua: &Lua) -> LuaResult<Vec<String>> {
        let rows = self.db.query(
            lua,
            &format!("SELECT queue FROM {STATE} ORDER BY queue"),
            &[],
        )?;
        let mut out = Vec::new();
        for i in 1..=rows.raw_len() {
            if let Value::Table(r) = rows.raw_get::<Value>(i)?
                && let Value::String(q) = r.get::<Value>("queue")?
            {
                out.push(q.to_str()?.to_string());
            }
        }
        Ok(out)
    }
}

pub const STATE: &str = "_orbita_queue_state";
pub const LOCKS: &str = "_orbita_queue_locks";

impl Store for DatabaseStore {
    fn acquire(&self, _lua: &Lua, key: &str, ttl_secs: u64) -> LuaResult<bool> {
        let now = now_ms();
        self.db.exec(
            &format!("DELETE FROM {LOCKS} WHERE lock_key = ? AND expires_at < ?"),
            &[text(key), int(now)],
        )?;
        let insert = match self.db.dialect() {
            DbDialect::Mysql => {
                format!("INSERT IGNORE INTO {LOCKS} (lock_key, expires_at, n) VALUES (?, ?, 1)")
            }
            _ => format!(
                "INSERT INTO {LOCKS} (lock_key, expires_at, n) VALUES (?, ?, 1) ON CONFLICT (lock_key) DO NOTHING"
            ),
        };
        Ok(self
            .db
            .exec(&insert, &[text(key), int(now + (ttl_secs as i64) * 1000)])?
            == 1)
    }

    fn release(&self, _lua: &Lua, key: &str) -> LuaResult<()> {
        self.db.exec(
            &format!("DELETE FROM {LOCKS} WHERE lock_key = ?"),
            &[text(key)],
        )?;
        Ok(())
    }

    fn add(&self, lua: &Lua, key: &str, delta: i64, ttl_secs: u64) -> LuaResult<i64> {
        let slot = format!("counter:{key}");
        let expires = now_ms() + (ttl_secs as i64) * 1000;
        let upsert = match self.db.dialect() {
            DbDialect::Mysql => format!(
                "INSERT INTO {LOCKS} (lock_key, expires_at, n) VALUES (?, ?, ?) ON DUPLICATE KEY UPDATE n = n + ?, expires_at = ?"
            ),
            _ => format!(
                "INSERT INTO {LOCKS} (lock_key, expires_at, n) VALUES (?, ?, ?) ON CONFLICT (lock_key) DO UPDATE SET n = {LOCKS}.n + ?, expires_at = ?"
            ),
        };
        self.db.exec(
            &upsert,
            &[
                text(&slot),
                int(expires),
                int(delta),
                int(delta),
                int(expires),
            ],
        )?;
        self.get(lua, key)
    }

    fn get(&self, lua: &Lua, key: &str) -> LuaResult<i64> {
        let rows = self.db.query(
            lua,
            &format!("SELECT n FROM {LOCKS} WHERE lock_key = ?"),
            &[text(&format!("counter:{key}"))],
        )?;
        Ok(match rows.raw_get::<Value>(1)? {
            Value::Table(r) => match r.get::<Value>("n")? {
                Value::Integer(n) => i64::from(n),
                Value::Number(n) => n as i64,
                _ => 0,
            },
            _ => 0,
        })
    }

    fn hit(&self, lua: &Lua, key: &str, window_secs: u64) -> LuaResult<i64> {
        let now = now_ms();
        let window = (window_secs.max(1) as i64) * 1000;
        // One row per window: the window's number is part of the key.
        let slot = format!("{key}#{}", now / window);
        self.db.exec(
            &format!("DELETE FROM {LOCKS} WHERE expires_at < ?"),
            &[int(now)],
        )?;
        let upsert = match self.db.dialect() {
            DbDialect::Mysql => format!(
                "INSERT INTO {LOCKS} (lock_key, expires_at, n) VALUES (?, ?, 1) ON DUPLICATE KEY UPDATE n = n + 1"
            ),
            _ => format!(
                "INSERT INTO {LOCKS} (lock_key, expires_at, n) VALUES (?, ?, 1) ON CONFLICT (lock_key) DO UPDATE SET n = {LOCKS}.n + 1"
            ),
        };
        self.db
            .exec(&upsert, &[text(&slot), int((now / window + 1) * window)])?;
        let rows = self.db.query(
            lua,
            &format!("SELECT n FROM {LOCKS} WHERE lock_key = ?"),
            &[text(&slot)],
        )?;
        Ok(match rows.raw_get::<Value>(1)? {
            Value::Table(r) => match r.get::<Value>("n")? {
                Value::Integer(n) => i64::from(n),
                Value::Number(n) => n as i64,
                _ => 1,
            },
            _ => 1,
        })
    }
}
