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

pub trait Driver: Send + Sync {
    fn name(&self) -> &str;
    fn capabilities(&self) -> Capabilities;

    fn push(&self, lua: &Lua, job: &Job) -> LuaResult<PushOutcome>;
    /// Claims up to `limit` ready jobs from `queues` (in priority order) for `lease_secs`.
    fn reserve(
        &self,
        lua: &Lua,
        queues: &[String],
        limit: usize,
        lease_secs: u64,
    ) -> LuaResult<Vec<Job>>;
    fn ack(&self, lua: &Lua, job: &Job, result: Option<&str>) -> LuaResult<()>;
    fn release(&self, lua: &Lua, job: &Job, delay_secs: u64, error: &str) -> LuaResult<()>;
    fn fail(&self, lua: &Lua, job: &Job, error: &str) -> LuaResult<()>;

    /// Whether `dispatch` inside a `db:transaction` is part of that transaction.
    fn transactional(&self) -> bool {
        false
    }

    fn stats(&self, _lua: &Lua, _queue: Option<&str>) -> LuaResult<QueueStats> {
        Err(unsupported(self.name(), "stats"))
    }
    fn status(&self, _lua: &Lua, _id: &JobId) -> LuaResult<Option<JobStatus>> {
        Err(unsupported(self.name(), "status"))
    }
}

pub fn unsupported(driver: &str, feature: &str) -> mlua::Error {
    mlua::Error::RuntimeError(format!(
        "ob:queue: the \"{driver}\" driver does not support {feature}"
    ))
}
