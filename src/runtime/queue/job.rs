//! The job envelope and the options that shape it (`ob:queue`).

use mlua::{Lua, Result as LuaResult, Table, Value};

/// How a driver names a job. The database driver uses its row number, the brokers use the id they
/// assign; callers treat it as opaque and hand it back as they got it.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum JobId {
    Int(i64),
    Str(String),
}

impl JobId {
    pub fn to_lua(&self, lua: &Lua) -> LuaResult<Value> {
        Ok(match self {
            JobId::Int(n) => match i32::try_from(*n) {
                Ok(i) => Value::Integer(i),
                Err(_) => Value::Number(*n as f64),
            },
            JobId::Str(s) => Value::String(lua.create_string(s)?),
        })
    }

    pub fn from_lua(v: &Value) -> Option<JobId> {
        match v {
            Value::Integer(i) => Some(JobId::Int(i64::from(*i))),
            Value::Number(n) if n.fract() == 0.0 => Some(JobId::Int(*n as i64)),
            Value::String(s) => s.to_str().ok().map(|s| JobId::Str(s.to_string())),
            _ => None,
        }
    }

    pub fn text(&self) -> String {
        match self {
            JobId::Int(n) => n.to_string(),
            JobId::Str(s) => s.clone(),
        }
    }
}

/// A job as it travels between the application, the driver and the worker.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Job {
    pub id: Option<JobId>,
    pub name: String,
    pub queue: String,
    /// The payload as JSON text.
    pub payload: String,
    /// Attempts made so far, including the one in progress once the job is reserved.
    pub attempts: u32,
    /// Total attempts allowed, the first included.
    pub tries: u32,
    /// Seconds to wait before retry 1, 2, 3...; the last value repeats. Empty = exponential.
    pub backoff: Vec<u64>,
    /// Seconds a handler may run.
    pub timeout: u64,
    /// When the job becomes ready (ms since the epoch).
    pub available_at: i64,
    pub unique_key: Option<String>,
    pub unique_for: Option<u64>,
    pub chain: Option<String>,
    pub on_failure: Option<String>,
    /// `request_id` / `trace_id` of the request that dispatched the job, as JSON text.
    pub context: Option<String>,
    pub created_at: i64,
    /// Set by the driver when it hands the job out: proves this worker still owns it.
    #[serde(skip)]
    pub reservation: Option<String>,
}

pub const DEFAULT_QUEUE: &str = "default";
pub const DEFAULT_TRIES: u32 = 3;
pub const DEFAULT_TIMEOUT: u64 = 60;
/// A result larger than this is not stored.
pub const MAX_RESULT_BYTES: usize = 64 * 1024;

/// What `queue.define` and `queue.dispatch` can set.
#[derive(Clone, Debug, Default)]
pub struct JobOptions {
    pub queue: Option<String>,
    pub tries: Option<u32>,
    pub backoff: Option<Vec<u64>>,
    pub timeout: Option<u64>,
    pub delay: Option<u64>,
    pub unique_key: Option<String>,
    pub unique_for: Option<u64>,
}

impl JobOptions {
    /// `self` with every field `over` sets replacing the one in `self`.
    pub fn merged(&self, over: &JobOptions) -> JobOptions {
        JobOptions {
            queue: over.queue.clone().or_else(|| self.queue.clone()),
            tries: over.tries.or(self.tries),
            backoff: over.backoff.clone().or_else(|| self.backoff.clone()),
            timeout: over.timeout.or(self.timeout),
            delay: over.delay.or(self.delay),
            unique_key: over.unique_key.clone().or_else(|| self.unique_key.clone()),
            unique_for: over.unique_for.or(self.unique_for),
        }
    }

    /// The options as JSON, for a chained job stored inside another job.
    pub fn to_json(&self) -> serde_json::Value {
        let mut m = serde_json::Map::new();
        if let Some(q) = &self.queue {
            m.insert("queue".into(), q.clone().into());
        }
        if let Some(n) = self.tries {
            m.insert("tries".into(), n.into());
        }
        if let Some(b) = &self.backoff {
            m.insert("backoff".into(), b.clone().into());
        }
        if let Some(n) = self.timeout {
            m.insert("timeout".into(), n.into());
        }
        if let Some(n) = self.delay {
            m.insert("delay".into(), n.into());
        }
        if let Some(k) = &self.unique_key {
            m.insert("unique_key".into(), k.clone().into());
        }
        if let Some(n) = self.unique_for {
            m.insert("unique_for".into(), n.into());
        }
        serde_json::Value::Object(m)
    }

    pub fn from_json(v: &serde_json::Value) -> JobOptions {
        let n = |k: &str| v.get(k).and_then(serde_json::Value::as_u64);
        JobOptions {
            queue: v.get("queue").and_then(|q| q.as_str()).map(String::from),
            tries: n("tries").map(|t| t as u32),
            backoff: v
                .get("backoff")
                .and_then(|b| b.as_array())
                .map(|a| a.iter().filter_map(serde_json::Value::as_u64).collect()),
            timeout: n("timeout"),
            delay: n("delay"),
            unique_key: v
                .get("unique_key")
                .and_then(|k| k.as_str())
                .map(String::from),
            unique_for: n("unique_for"),
        }
    }

    pub fn from_lua(opts: Option<&Table>) -> LuaResult<JobOptions> {
        let Some(t) = opts else {
            return Ok(JobOptions::default());
        };
        let tries = match secs(t, "tries")? {
            Some(0) => return Err(err("tries must be at least 1")),
            Some(n) => Some(u32::try_from(n).map_err(|_| err("tries is too large"))?),
            None => None,
        };
        // The 0.9.5 name: retries after the first attempt.
        let tries = match (tries, secs(t, "max_retries")?) {
            (Some(n), _) => Some(n),
            (None, Some(r)) => {
                Some(u32::try_from(r).map_err(|_| err("max_retries is too large"))? + 1)
            }
            (None, None) => None,
        };
        let backoff = match t.get::<Value>("backoff")? {
            Value::Nil => None,
            Value::Table(list) => {
                let mut out = Vec::new();
                for v in list.sequence_values::<Value>() {
                    out.push(duration(&v?, "backoff")?);
                }
                Some(out)
            }
            other => Some(vec![duration(&other, "backoff")?]),
        };
        Ok(JobOptions {
            queue: match t.get::<Value>("queue")? {
                Value::Nil => None,
                Value::String(s) => Some(s.to_str()?.to_string()),
                _ => return Err(err("queue must be a string")),
            },
            tries,
            backoff,
            timeout: secs(t, "timeout")?,
            delay: secs(t, "delay")?,
            unique_key: match t.get::<Value>("unique_key")? {
                Value::Nil => None,
                Value::String(s) => Some(s.to_str()?.to_string()),
                _ => return Err(err("unique_key must be a string")),
            },
            unique_for: secs(t, "unique_for")?,
        })
    }
}

fn err(msg: &str) -> mlua::Error {
    mlua::Error::RuntimeError(format!("ob:queue: {msg}"))
}

fn duration(v: &Value, what: &str) -> LuaResult<u64> {
    match v {
        Value::Integer(i) if *i >= 0 => Ok(*i as u64),
        Value::Number(n) if n.is_finite() && *n >= 0.0 => Ok(*n as u64),
        Value::String(s) => crate::runtime::context::parse_duration_secs(&s.to_str()?)
            .map_err(|e| err(&format!("{what}: {e}"))),
        _ => Err(err(&format!(
            "{what} must be a number of seconds or a duration such as \"5m\""
        ))),
    }
}

fn secs(t: &Table, key: &str) -> LuaResult<Option<u64>> {
    match t.get::<Value>(key)? {
        Value::Nil => Ok(None),
        v => Ok(Some(duration(&v, key)?)),
    }
}

/// Seconds to wait before the retry that follows attempt number `attempts`.
pub fn retry_delay(backoff: &[u64], attempts: u32) -> u64 {
    if backoff.is_empty() {
        return 2u64.pow(attempts.min(8));
    }
    let idx = (attempts.saturating_sub(1) as usize).min(backoff.len() - 1);
    backoff[idx]
}

pub fn now_ms() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_follow_the_list_and_repeat_the_last_value() {
        assert_eq!(retry_delay(&[10, 60, 300], 1), 10);
        assert_eq!(retry_delay(&[10, 60, 300], 2), 60);
        assert_eq!(retry_delay(&[10, 60, 300], 3), 300);
        assert_eq!(retry_delay(&[10, 60, 300], 9), 300);
        assert_eq!(retry_delay(&[], 1), 2);
        assert_eq!(retry_delay(&[], 3), 8);
        assert_eq!(retry_delay(&[], 40), 256);
    }

    #[test]
    fn merged_options_prefer_the_dispatch_call() {
        let def = JobOptions {
            queue: Some("mailers".into()),
            tries: Some(5),
            ..Default::default()
        };
        let call = JobOptions {
            tries: Some(1),
            delay: Some(10),
            ..Default::default()
        };
        let m = def.merged(&call);
        assert_eq!(m.queue.as_deref(), Some("mailers"));
        assert_eq!(m.tries, Some(1));
        assert_eq!(m.delay, Some(10));
    }
}
