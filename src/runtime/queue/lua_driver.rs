//! Drivers written in Lua: `queue.register_driver(name, { ... })`.
//!
//! A job crosses the boundary as a table with `id`, `name`, `queue`, `payload` (decoded),
//! `attempts`, `tries`, `available_at` (ms), `unique_key` and `body`: the whole envelope as JSON
//! text, which is what a driver stores and hands back from `reserve`.
//!
//! ```lua
//! queue.register_driver("files", {
//!   capabilities = { delay = true, leases = true },
//!   push    = function(job) ... return id end,                  -- nil: duplicate
//!   reserve = function(queues, limit, lease_secs)               -- lease_secs may be nil
//!     return { { body = "<json>", receipt = "...", attempts = 1 } }
//!   end,
//!   ack     = function(receipt, job) end,
//!   release = function(receipt, delay_secs, error, job) end,
//!   fail    = function(receipt, error, job) end,
//!   -- optional: requeue, stats, status, failed, retry, forget, flush, prune, pause, resume,
//!   --           paused, acquire / release_lock / hit / add / get (a store), reset
//! })
//! ```

use std::sync::Arc;

use mlua::{Function, Lua, LuaSerdeExt, Result as LuaResult, Table, Value};

use super::driver::{Capabilities, Driver, JobStatus, PushOutcome, QueueStats, Store, unsupported};
use super::job::{Job, JobId};

fn rt(msg: impl std::fmt::Display) -> mlua::Error {
    mlua::Error::RuntimeError(format!("ob:queue custom driver: {msg}"))
}

pub struct LuaDriver {
    name: String,
    api: Table,
    caps: Capabilities,
    store: Option<Arc<LuaStore>>,
}

struct LuaStore {
    api: Table,
}

fn flag(t: &Table, key: &str) -> bool {
    matches!(t.get::<Value>(key), Ok(Value::Boolean(true)))
}

impl LuaDriver {
    pub fn new(name: &str, api: Table) -> LuaResult<Self> {
        for required in ["push", "reserve", "ack", "release", "fail"] {
            if !matches!(api.get::<Value>(required)?, Value::Function(_)) {
                return Err(rt(format!(
                    "the driver \"{name}\" must define the function `{required}`"
                )));
            }
        }
        let caps = match api.get::<Value>("capabilities")? {
            Value::Table(c) => Capabilities {
                delay: flag(&c, "delay"),
                unique: flag(&c, "unique"),
                status: flag(&c, "status"),
                stats: flag(&c, "stats"),
                failed: flag(&c, "failed"),
                prune: flag(&c, "prune"),
                pause: flag(&c, "pause"),
                leases: flag(&c, "leases"),
                delay_max: match c.get::<Value>("delay_max")? {
                    Value::Integer(n) if n >= 0 => Some(n as u64),
                    Value::Number(n) if n >= 0.0 => Some(n as u64),
                    _ => None,
                },
            },
            _ => Capabilities::default(),
        };
        let has_store = ["acquire", "release_lock", "hit"]
            .iter()
            .all(|k| matches!(api.get::<Value>(*k), Ok(Value::Function(_))));
        Ok(Self {
            name: name.to_string(),
            store: has_store.then(|| Arc::new(LuaStore { api: api.clone() })),
            api,
            caps,
        })
    }

    fn function(&self, name: &str) -> Option<Function> {
        match self.api.get::<Value>(name) {
            Ok(Value::Function(f)) => Some(f),
            _ => None,
        }
    }

    fn need(&self, name: &str, feature: &str) -> LuaResult<Function> {
        self.function(name)
            .ok_or_else(|| unsupported(&self.name, feature))
    }

    fn job_table(&self, lua: &Lua, job: &Job) -> LuaResult<Table> {
        let t = lua.create_table()?;
        if let Some(id) = &job.id {
            t.set("id", id.to_lua(lua)?)?;
        }
        t.set("name", job.name.as_str())?;
        t.set("queue", job.queue.as_str())?;
        let payload: serde_json::Value = serde_json::from_str(&job.payload).unwrap_or_default();
        t.set("payload", lua.to_value(&payload)?)?;
        t.set("attempts", job.attempts)?;
        t.set("tries", job.tries)?;
        t.set("available_at", job.available_at)?;
        t.set("unique_key", job.unique_key.as_deref())?;
        t.set(
            "body",
            serde_json::to_string(job).map_err(|e| rt(format!("job: {e}")))?,
        )?;
        Ok(t)
    }

    fn receipt(job: &Job) -> Option<&str> {
        job.reservation.as_deref()
    }

    fn status_from(&self, t: &Table, fallback: Option<&JobId>) -> LuaResult<JobStatus> {
        let s = |k: &str| -> Option<String> {
            match t.get::<Value>(k) {
                Ok(Value::String(v)) => v.to_str().ok().map(|v| v.to_string()),
                _ => None,
            }
        };
        let n = |k: &str| -> Option<i64> {
            match t.get::<Value>(k) {
                Ok(Value::Integer(i)) => Some(i64::from(i)),
                Ok(Value::Number(f)) => Some(f as i64),
                _ => None,
            }
        };
        Ok(JobStatus {
            id: JobId::from_lua(&t.get::<Value>("id")?)
                .or_else(|| fallback.cloned())
                .unwrap_or(JobId::Int(0)),
            name: s("name").unwrap_or_default(),
            queue: s("queue").unwrap_or_default(),
            status: s("status").unwrap_or_default(),
            attempts: n("attempts").unwrap_or(0) as u32,
            tries: n("tries").unwrap_or(0) as u32,
            created_at: n("enqueued_at").unwrap_or(0),
            started_at: n("started_at"),
            finished_at: n("finished_at"),
            last_error: s("last_error"),
            result: s("result"),
        })
    }
}

impl Driver for LuaDriver {
    fn name(&self) -> &str {
        &self.name
    }

    fn capabilities(&self) -> Capabilities {
        self.caps
    }

    fn store(&self) -> Option<Arc<dyn Store>> {
        self.store.clone().map(|s| s as Arc<dyn Store>)
    }

    fn push(&self, lua: &Lua, job: &Job) -> LuaResult<PushOutcome> {
        let f = self.need("push", "push")?;
        match f.call::<Value>(self.job_table(lua, job)?)? {
            Value::Nil | Value::Boolean(false) => Ok(PushOutcome::Duplicate),
            v => Ok(PushOutcome::Pushed(
                JobId::from_lua(&v).unwrap_or_else(|| JobId::Str(String::new())),
            )),
        }
    }

    fn reserve(
        &self,
        lua: &Lua,
        queues: &[String],
        limit: usize,
        lease_secs: Option<u64>,
    ) -> LuaResult<Vec<Job>> {
        let f = self.need("reserve", "reserve")?;
        let names = lua.create_sequence_from(queues.iter().map(String::as_str))?;
        let reply: Value = f.call((names, limit, lease_secs))?;
        let Value::Table(list) = reply else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for item in list.sequence_values::<Table>() {
            let item = item?;
            let body: String = item.get("body").map_err(|_| {
                rt("reserve must return tables with a `body` (the JSON string push received)")
            })?;
            let mut job: Job =
                serde_json::from_str(&body).map_err(|e| rt(format!("body is not a job: {e}")))?;
            if let Value::Integer(n) = item.get::<Value>("attempts")? {
                job.attempts = n.max(1) as u32;
            } else if let Value::Number(n) = item.get::<Value>("attempts")? {
                job.attempts = n.max(1.0) as u32;
            } else {
                job.attempts += 1;
            }
            job.reservation = match item.get::<Value>("receipt")? {
                Value::String(s) => Some(s.to_str()?.to_string()),
                Value::Integer(n) => Some(n.to_string()),
                Value::Number(n) => Some((n as i64).to_string()),
                _ => None,
            };
            out.push(job);
        }
        Ok(out)
    }

    fn ack(&self, lua: &Lua, job: &Job, _result: Option<&str>) -> LuaResult<()> {
        self.need("ack", "ack")?
            .call::<()>((Self::receipt(job), self.job_table(lua, job)?))
    }

    fn release(&self, lua: &Lua, job: &Job, delay_secs: u64, error: &str) -> LuaResult<()> {
        self.need("release", "release")?.call::<()>((
            Self::receipt(job),
            delay_secs,
            error,
            self.job_table(lua, job)?,
        ))
    }

    fn fail(&self, lua: &Lua, job: &Job, error: &str) -> LuaResult<()> {
        self.need("fail", "fail")?.call::<()>((
            Self::receipt(job),
            error,
            self.job_table(lua, job)?,
        ))
    }

    fn requeue(&self, lua: &Lua, job: &Job, delay_secs: u64) -> LuaResult<()> {
        match self.function("requeue") {
            Some(f) => f.call::<()>((Self::receipt(job), delay_secs, self.job_table(lua, job)?)),
            None => self.release(lua, job, delay_secs, ""),
        }
    }

    fn stats(&self, lua: &Lua, queue: Option<&str>) -> LuaResult<QueueStats> {
        let f = self.need("stats", "stats")?;
        let Value::Table(t) = f.call::<Value>(queue.unwrap_or("default"))? else {
            return Ok(QueueStats::default());
        };
        let n = |k: &str| -> i64 {
            match t.get::<Value>(k) {
                Ok(Value::Integer(i)) => i64::from(i),
                Ok(Value::Number(f)) => f as i64,
                _ => 0,
            }
        };
        let _ = lua;
        Ok(QueueStats {
            pending: n("pending"),
            running: n("running"),
            done: n("done"),
            failed: n("failed"),
            oldest_age: n("oldest_age"),
        })
    }

    fn status(&self, _lua: &Lua, id: &JobId) -> LuaResult<Option<JobStatus>> {
        match self
            .need("status", "queue.status")?
            .call::<Value>(id.to_lua(_lua)?)?
        {
            Value::Table(t) => Ok(Some(self.status_from(&t, Some(id))?)),
            _ => Ok(None),
        }
    }

    fn failed(&self, _lua: &Lua, limit: usize) -> LuaResult<Vec<JobStatus>> {
        let Value::Table(list) = self
            .need("failed", "listing failed jobs")?
            .call::<Value>(limit)?
        else {
            return Ok(Vec::new());
        };
        list.sequence_values::<Table>()
            .map(|t| self.status_from(&t?, None))
            .collect()
    }

    fn retry(&self, lua: &Lua, id: Option<&JobId>) -> LuaResult<usize> {
        let arg = match id {
            Some(i) => i.to_lua(lua)?,
            None => Value::Nil,
        };
        Ok(self
            .need("retry", "retrying failed jobs")?
            .call::<Option<usize>>(arg)?
            .unwrap_or(0))
    }

    fn forget(&self, lua: &Lua, id: &JobId) -> LuaResult<bool> {
        self.need("forget", "forgetting failed jobs")?
            .call::<bool>(id.to_lua(lua)?)
    }

    fn flush(&self, _lua: &Lua) -> LuaResult<usize> {
        Ok(self
            .need("flush", "flushing failed jobs")?
            .call::<Option<usize>>(())?
            .unwrap_or(0))
    }

    fn prune(&self, _lua: &Lua, done_before: i64, failed_before: i64) -> LuaResult<usize> {
        Ok(self
            .need("prune", "pruning")?
            .call::<Option<usize>>((done_before, failed_before))?
            .unwrap_or(0))
    }

    fn set_paused(&self, _lua: &Lua, queue: &str, paused: bool) -> LuaResult<()> {
        self.need(if paused { "pause" } else { "resume" }, "pause")?
            .call::<()>(queue)
    }

    fn paused(&self, _lua: &Lua) -> LuaResult<Vec<String>> {
        match self.function("paused") {
            Some(f) => match f.call::<Value>(())? {
                Value::Table(t) => t.sequence_values::<String>().collect(),
                _ => Ok(Vec::new()),
            },
            None => Ok(Vec::new()),
        }
    }

    #[cfg(test)]
    fn reset_for_tests(&self, _lua: &Lua) -> LuaResult<()> {
        if let Some(f) = self.function("reset") {
            f.call::<()>(())?;
        }
        Ok(())
    }
}

impl Store for LuaStore {
    fn acquire(&self, _lua: &Lua, key: &str, ttl_secs: u64) -> LuaResult<bool> {
        let f: Function = self.api.get("acquire")?;
        f.call::<bool>((key, ttl_secs))
    }

    fn release(&self, _lua: &Lua, key: &str) -> LuaResult<()> {
        let f: Function = self.api.get("release_lock")?;
        f.call::<()>(key)
    }

    fn add(&self, _lua: &Lua, key: &str, delta: i64, ttl_secs: u64) -> LuaResult<i64> {
        match self.api.get::<Value>("add")? {
            Value::Function(f) => f.call::<i64>((key, delta, ttl_secs)),
            _ => Err(unsupported(
                "custom driver",
                "counters (define `add` and `get` to allow batches)",
            )),
        }
    }

    fn get(&self, _lua: &Lua, key: &str) -> LuaResult<i64> {
        match self.api.get::<Value>("get")? {
            Value::Function(f) => Ok(f.call::<Option<i64>>(key)?.unwrap_or(0)),
            _ => Err(unsupported(
                "custom driver",
                "counters (define `add` and `get` to allow batches)",
            )),
        }
    }

    fn hit(&self, _lua: &Lua, key: &str, window_secs: u64) -> LuaResult<i64> {
        let f: Function = self.api.get("hit")?;
        f.call::<i64>((key, window_secs))
    }
}
