//! What every queue driver implements (the built-in ones and, later, drivers written in Lua).

use mlua::{Lua, Result as LuaResult};

use super::job::{Job, JobId};

/// What a driver can do beyond the five required operations. Asking for something a driver
/// lacks is an error that says which driver and which feature.
#[derive(Clone, Copy, Debug, Default)]
pub struct Capabilities {
    pub delay: bool,
    pub unique: bool,
    pub status: bool,
    pub stats: bool,
    pub failed: bool,
    pub prune: bool,
    pub pause: bool,
    /// A job nobody acknowledged in time is delivered again (a lease or visibility timeout).
    pub leases: bool,
    /// Longest `delay` in seconds the driver supports; `None` = unlimited.
    pub delay_max: Option<u64>,
}

pub enum PushOutcome {
    Pushed(JobId),
    /// A job with the same `unique_key` is already waiting or running.
    Duplicate,
}

#[derive(Clone, Debug, Default)]
pub struct QueueStats {
    pub pending: i64,
    pub running: i64,
    pub done: i64,
    pub failed: i64,
    /// Age in seconds of the oldest pending job that is ready to run.
    pub oldest_age: i64,
}

#[derive(Clone, Debug)]
pub struct JobStatus {
    pub id: JobId,
    pub name: String,
    pub queue: String,
    pub status: String,
    pub attempts: u32,
    pub tries: u32,
    pub created_at: i64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub last_error: Option<String>,
    pub result: Option<String>,
}

/// Shared state the queue needs besides the jobs: locks (unique jobs, no overlapping) and
/// counters (rate limits). The `database` driver keeps them in the application database, so a lock
/// taken inside `db:transaction` is released by a rollback.
pub trait Store: Send + Sync {
    /// Takes the lock `key` for `ttl_secs`. `false` when someone holds it.
    fn acquire(&self, lua: &Lua, key: &str, ttl_secs: u64) -> LuaResult<bool>;
    fn release(&self, lua: &Lua, key: &str) -> LuaResult<()>;
    /// Counts one hit in the current window of `window_secs` and returns the count so far.
    fn hit(&self, lua: &Lua, key: &str, window_secs: u64) -> LuaResult<i64>;
    /// Adds `delta` to the counter `key` (kept `ttl_secs` after the last change) and returns the
    /// new value. Batches count their jobs with it.
    fn add(&self, _lua: &Lua, _key: &str, _delta: i64, _ttl_secs: u64) -> LuaResult<i64> {
        Err(unsupported("this store", "counters (needed by batches)"))
    }
    /// The counter `key`, `0` when it does not exist.
    fn get(&self, _lua: &Lua, _key: &str) -> LuaResult<i64> {
        Err(unsupported("this store", "counters (needed by batches)"))
    }
}

pub trait Driver: Send + Sync {
    fn name(&self) -> &str;
    fn capabilities(&self) -> Capabilities;

    fn push(&self, lua: &Lua, job: &Job) -> LuaResult<PushOutcome>;
    /// Claims up to `limit` ready jobs from `queues` (in priority order) for `lease_secs`.
    ///
    /// `lease_secs` is how long a worker may hold a job before it is delivered again. `None` means
    /// the job's own `timeout` plus a margin, which is what the worker uses.
    fn reserve(
        &self,
        lua: &Lua,
        queues: &[String],
        limit: usize,
        lease_secs: Option<u64>,
    ) -> LuaResult<Vec<Job>>;
    fn ack(&self, lua: &Lua, job: &Job, result: Option<&str>) -> LuaResult<()>;
    fn release(&self, lua: &Lua, job: &Job, delay_secs: u64, error: &str) -> LuaResult<()>;
    fn fail(&self, lua: &Lua, job: &Job, error: &str) -> LuaResult<()>;

    /// Locks and counters for unique jobs, `without_overlapping` and `rate_limit`.
    fn store(&self) -> Option<std::sync::Arc<dyn Store>> {
        None
    }

    /// Puts a reserved job back after `delay_secs` without counting the attempt it consumed
    /// (a middleware that refused to run it is not a failure).
    fn requeue(&self, lua: &Lua, job: &Job, delay_secs: u64) -> LuaResult<()> {
        self.release(lua, job, delay_secs, "")
    }

    /// Whether `dispatch` inside a `db:transaction` is part of that transaction.
    fn transactional(&self) -> bool {
        false
    }

    /// Empties everything this driver stored (tests share a server between runs).
    #[cfg(test)]
    fn reset_for_tests(&self, _lua: &Lua) -> LuaResult<()>;

    fn stats(&self, _lua: &Lua, _queue: Option<&str>) -> LuaResult<QueueStats> {
        Err(unsupported(self.name(), "stats"))
    }
    fn status(&self, _lua: &Lua, _id: &JobId) -> LuaResult<Option<JobStatus>> {
        Err(unsupported(self.name(), "status"))
    }
    /// The most recent failed jobs.
    fn failed(&self, _lua: &Lua, _limit: usize) -> LuaResult<Vec<JobStatus>> {
        Err(unsupported(self.name(), "listing failed jobs"))
    }
    /// Puts failed jobs back in the queue: one by id, or all of them. Returns how many.
    fn retry(&self, _lua: &Lua, _id: Option<&JobId>) -> LuaResult<usize> {
        Err(unsupported(self.name(), "retrying failed jobs"))
    }
    fn forget(&self, _lua: &Lua, _id: &JobId) -> LuaResult<bool> {
        Err(unsupported(self.name(), "forgetting failed jobs"))
    }
    fn flush(&self, _lua: &Lua) -> LuaResult<usize> {
        Err(unsupported(self.name(), "flushing failed jobs"))
    }
    /// Removes finished jobs older than `done_before` and failed ones older than `failed_before`
    /// (milliseconds since the epoch). Returns how many.
    fn prune(&self, _lua: &Lua, _done_before: i64, _failed_before: i64) -> LuaResult<usize> {
        Err(unsupported(self.name(), "pruning"))
    }
    fn set_paused(&self, _lua: &Lua, _queue: &str, _paused: bool) -> LuaResult<()> {
        Err(unsupported(self.name(), "pause"))
    }
    fn paused(&self, _lua: &Lua) -> LuaResult<Vec<String>> {
        Err(unsupported(self.name(), "pause"))
    }
}

pub fn unsupported(driver: &str, feature: &str) -> mlua::Error {
    mlua::Error::RuntimeError(format!(
        "ob:queue: the \"{driver}\" driver does not support {feature}"
    ))
}
