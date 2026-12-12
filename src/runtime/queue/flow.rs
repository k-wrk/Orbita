//! What happens around a job: middleware, chains, failure hooks and schedules.

use mlua::{Function, Lua, Result as LuaResult, Table, Value};

use super::job::{Job, JobOptions};
use super::{Outcome, QueueRuntime, rt_err, runtime};
use crate::runtime::stdlib::RuntimeContext;

/// Calls the middleware in order, then the handler. A middleware receives `(job, next, payload)`
/// and returns what `next()` returned, or `queue.release(seconds)` to put the job back untouched.
const RUNNER: &str = r#"
local handler, middleware, payload, job = ...
local i = 0
local function nxt()
    i = i + 1
    local m = middleware[i]
    if m then return m(job, nxt, payload) end
    return handler(payload, job)
end
return nxt()
"#;

pub fn runner(lua: &Lua) -> LuaResult<Function> {
    lua.load(RUNNER).set_name("=queue.runner").into_function()
}

impl Outcome {
    /// A handler's return value or error as an outcome. `queue.release(n)` asks for a requeue.
    pub fn from_call(result: LuaResult<Value>) -> Outcome {
        match result {
            Ok(Value::Table(t)) => match t.raw_get::<Value>("__release") {
                Ok(Value::Integer(n)) => Outcome::Requeue(n.max(0) as u64),
                Ok(Value::Number(n)) => Outcome::Requeue(n.max(0.0) as u64),
                _ => Outcome::Done(Value::Table(t)),
            },
            Ok(v) => Outcome::Done(v),
            Err(e) => Outcome::Failed(e.to_string()),
        }
    }
}

pub fn unique_lock(name: &str, key: &str) -> String {
    format!("unique:{name}:{key}")
}

/// `middleware = { ... }` from the options of `queue.define`.
pub fn middleware_from(opts: Option<&Table>) -> LuaResult<Vec<Function>> {
    let Some(opts) = opts else {
        return Ok(Vec::new());
    };
    match opts.get::<Value>("middleware")? {
        Value::Nil => Ok(Vec::new()),
        Value::Table(list) => list
            .sequence_values::<Function>()
            .collect::<LuaResult<Vec<_>>>()
            .map_err(|_| rt_err("middleware must be a list of functions")),
        _ => Err(rt_err("middleware must be a list of functions")),
    }
}

/// One step of a chain, as stored inside the job before it.
#[derive(serde::Serialize, serde::Deserialize)]
struct Step {
    name: String,
    payload: serde_json::Value,
    #[serde(default)]
    opts: serde_json::Value,
}

impl QueueRuntime {
    /// Queues the next job of the chain `job` belongs to, if any.
    pub(super) fn next_in_chain(&self, lua: &Lua, job: &Job) -> LuaResult<()> {
        let Some(raw) = job.chain.as_deref().filter(|c| !c.is_empty()) else {
            return Ok(());
        };
        let mut steps: Vec<Step> = serde_json::from_str(raw).unwrap_or_default();
        if steps.is_empty() {
            return Ok(());
        }
        let next = steps.remove(0);
        let call = JobOptions::from_json(&next.opts);
        let mut queued = self.build_job(&next.name, next.payload.to_string(), &call)?;
        queued.chain =
            (!steps.is_empty()).then(|| serde_json::to_string(&steps).unwrap_or_default());
        queued.on_failure = job.on_failure.clone();
        self.enqueue(lua, queued)?;
        Ok(())
    }

    /// A job failed for good: queue its `on_failure` job with what went wrong.
    pub(super) fn notify_failure(&self, lua: &Lua, job: &Job, error: &str) {
        let Some(name) = job.on_failure.as_deref().filter(|n| !n.is_empty()) else {
            return;
        };
        let payload = serde_json::json!({
            "job": job.name,
            "queue": job.queue,
            "error": error,
            "payload": serde_json::from_str::<serde_json::Value>(&job.payload).unwrap_or_default(),
        });
        if let Ok(queued) = self.build_job(name, payload.to_string(), &JobOptions::default()) {
            let _ = self.enqueue(lua, queued);
        }
    }
}

/// `queue.chain({ {"a", payload}, {"b", payload, opts} }, { on_failure = "name" })`
fn chain(lua: &Lua, rt: &QueueRuntime, steps: Table, opts: Option<Table>) -> LuaResult<Value> {
    let mut list: Vec<Step> = Vec::new();
    for item in steps.sequence_values::<Table>() {
        let item = item?;
        let name: String = match item.get::<Value>(1)? {
            Value::String(s) => s.to_str()?.to_string(),
            _ => item.get("name")?,
        };
        let payload = match item.get::<Value>(2)? {
            Value::Nil => item.get::<Value>("payload")?,
            v => v,
        };
        let call = match item.get::<Value>(3)? {
            Value::Table(t) => JobOptions::from_lua(Some(&t))?,
            _ => JobOptions::default(),
        };
        list.push(Step {
            name,
            payload: serde_json::to_value(&payload)
                .map_err(|e| rt_err(format!("chain payload must be plain data: {e}")))?,
            opts: call.to_json(),
        });
    }
    if list.is_empty() {
        return Err(rt_err("queue.chain needs at least one job"));
    }
    let first = list.remove(0);
    let mut job = rt.build_job(
        &first.name,
        first.payload.to_string(),
        &JobOptions::from_json(&first.opts),
    )?;
    job.chain = (!list.is_empty()).then(|| serde_json::to_string(&list).unwrap_or_default());
    job.on_failure = match opts.map(|o| o.get::<Value>("on_failure")).transpose()? {
        Some(Value::String(s)) => Some(s.to_str()?.to_string()),
        _ => None,
    };
    match rt.enqueue(lua, job)? {
        Some(id) => id.to_lua(lua),
        None => Ok(Value::Nil),
    }
}

/// How often a scheduled job runs.
#[derive(Clone, Debug)]
pub enum Every {
    /// Every this many seconds.
    Seconds(u64),
    /// Every day at this many seconds after midnight UTC.
    DailyAt(u64),
}

#[derive(Clone, Debug)]
pub struct Schedule {
    pub name: String,
    pub job: String,
    pub every: Every,
    pub payload: String,
}

impl Schedule {
    /// The tick `now_secs` falls in, as a number that is the same on every machine.
    pub fn tick(&self, now_secs: u64) -> u64 {
        match self.every {
            Every::Seconds(s) => now_secs / s.max(1),
            Every::DailyAt(at) => (now_secs.saturating_sub(at)) / 86_400,
        }
    }

    pub fn period(&self) -> u64 {
        match self.every {
            Every::Seconds(s) => s.max(1),
            Every::DailyAt(_) => 86_400,
        }
    }
}

fn parse_time_of_day(raw: &str) -> Option<u64> {
    let (h, m) = raw.split_once(':')?;
    let (h, m): (u64, u64) = (h.trim().parse().ok()?, m.trim().parse().ok()?);
    (h < 24 && m < 60).then_some(h * 3600 + m * 60)
}

impl QueueRuntime {
    /// Dispatches every schedule whose tick has not been claimed yet. Across all workers each
    /// tick is claimed once, because the claim is a lock held until the tick ends.
    pub(super) fn run_schedules(&self, lua: &Lua) -> LuaResult<usize> {
        let Some(store) = self.driver.store() else {
            return Ok(0);
        };
        let schedules = self
            .schedules
            .lock()
            .map_err(|_| rt_err("schedules lock poisoned"))?
            .clone();
        let now = super::job::now_ms() as u64 / 1000;
        let mut dispatched = 0;
        for s in schedules {
            let key = format!("schedule:{}:{}", s.name, s.tick(now));
            if !store.acquire(lua, &key, s.period() * 2)? {
                continue;
            }
            let job = self.build_job(&s.job, s.payload.clone(), &JobOptions::default())?;
            self.enqueue(lua, job)?;
            dispatched += 1;
        }
        Ok(dispatched)
    }
}

pub fn install(lua: &Lua, t: &Table, ctx: &RuntimeContext) -> LuaResult<()> {
    let c = ctx.clone();
    t.set(
        "chain",
        lua.create_function(move |lua, (steps, opts): (Table, Option<Table>)| {
            chain(lua, &*runtime(lua, &c)?, steps, opts)
        })?,
    )?;

    // queue.release(seconds): what a middleware returns to put the job back without a failure.
    t.set(
        "release",
        lua.create_function(|lua, secs: Option<f64>| {
            let t = lua.create_table()?;
            t.raw_set("__release", secs.unwrap_or(0.0).max(0.0) as i64)?;
            Ok(t)
        })?,
    )?;

    // queue.schedule(name, { every = "1h" } | { daily_at = "03:00" }, { job = name, payload = {} })
    let c = ctx.clone();
    t.set(
        "schedule",
        lua.create_function(
            move |lua, (name, when, opts): (String, Table, Option<Table>)| {
                let every = match (when.get::<Value>("every")?, when.get::<Value>("daily_at")?) {
                    (Value::String(s), _) => Every::Seconds(
                        crate::runtime::context::parse_duration_secs(&s.to_str()?)
                            .map_err(|e| rt_err(format!("schedule every: {e}")))?,
                    ),
                    (Value::Integer(n), _) if n > 0 => Every::Seconds(n as u64),
                    (_, Value::String(s)) => {
                        Every::DailyAt(parse_time_of_day(&s.to_str()?).ok_or_else(|| {
                            rt_err("schedule daily_at must look like \"03:00\" (UTC)")
                        })?)
                    }
                    _ => {
                        return Err(rt_err(
                            "queue.schedule needs { every = \"1h\" } or { daily_at = \"03:00\" }",
                        ));
                    }
                };
                let (job, payload) = match &opts {
                    Some(o) => (
                        match o.get::<Value>("job")? {
                            Value::String(s) => s.to_str()?.to_string(),
                            _ => name.clone(),
                        },
                        serde_json::to_string(&o.get::<Value>("payload")?)
                            .map_err(|e| rt_err(format!("schedule payload: {e}")))?,
                    ),
                    None => (name.clone(), "null".to_string()),
                };
                let payload = if payload == "null" {
                    "{}".to_string()
                } else {
                    payload
                };
                let rt = runtime(lua, &c)?;
                let mut list = rt
                    .schedules
                    .lock()
                    .map_err(|_| rt_err("schedules lock poisoned"))?;
                list.retain(|s| s.name != name);
                list.push(Schedule {
                    name,
                    job,
                    every,
                    payload,
                });
                Ok(())
            },
        )?,
    )?;

    // queue.middleware.without_overlapping(key, { release = 10, ttl = 120 })
    // queue.middleware.rate_limit(name, { max = 10, per = 60 })
    let mw = lua.create_table()?;
    let c = ctx.clone();
    mw.set(
        "without_overlapping",
        lua.create_function(move |lua, (key, opts): (String, Option<Table>)| {
            let release_after = opt_u64(opts.as_ref(), "release")?.unwrap_or(10);
            let ttl = opt_u64(opts.as_ref(), "ttl")?;
            let c = c.clone();
            lua.create_function(move |lua, (job, next, payload): (Table, Function, Value)| {
                let rt = runtime(lua, &c)?;
                let store = rt
                    .driver
                    .store()
                    .ok_or_else(|| rt_err("without_overlapping needs a store ([queue] store)"))?;
                let lock = format!("overlap:{}", render(&key, &payload));
                let timeout: u64 = job.get("timeout").unwrap_or(60);
                if !store.acquire(lua, &lock, ttl.unwrap_or(timeout + 30))? {
                    return release_marker(lua, release_after);
                }
                let result = next.call::<Value>(());
                let _ = store.release(lua, &lock);
                result
            })
        })?,
    )?;
    let c = ctx.clone();
    mw.set(
        "rate_limit",
        lua.create_function(move |lua, (name, opts): (String, Table)| {
            let max: i64 = opts.get("max")?;
            let per = opt_u64(Some(&opts), "per")?.unwrap_or(60);
            let c = c.clone();
            lua.create_function(
                move |lua, (_job, next, _payload): (Table, Function, Value)| {
                    let rt = runtime(lua, &c)?;
                    let store = rt
                        .driver
                        .store()
                        .ok_or_else(|| rt_err("rate_limit needs a store ([queue] store)"))?;
                    if store.hit(lua, &format!("rate:{name}"), per)? > max {
                        // The window is over by the time the job comes back.
                        return release_marker(lua, per);
                    }
                    next.call::<Value>(())
                },
            )
        })?,
    )?;
    t.set("middleware", mw)?;
    Ok(())
}

fn release_marker(lua: &Lua, secs: u64) -> LuaResult<Value> {
    let t = lua.create_table()?;
    t.raw_set("__release", secs as i64)?;
    Ok(Value::Table(t))
}

fn opt_u64(opts: Option<&Table>, key: &str) -> LuaResult<Option<u64>> {
    let Some(o) = opts else {
        return Ok(None);
    };
    Ok(match o.get::<Value>(key)? {
        Value::Integer(n) if n >= 0 => Some(n as u64),
        Value::Number(n) if n >= 0.0 => Some(n as u64),
        Value::String(s) => Some(
            crate::runtime::context::parse_duration_secs(&s.to_str()?)
                .map_err(|e| rt_err(format!("{key}: {e}")))?,
        ),
        _ => None,
    })
}

/// Replaces `{field}` in `template` with the payload's field (`{user_id}` -> `42`).
fn render(template: &str, payload: &Value) -> String {
    let Value::Table(p) = payload else {
        return template.to_string();
    };
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let Some(end) = rest[start..].find('}') else {
            break;
        };
        let field = &rest[start + 1..start + end];
        let value = match p.get::<Value>(field) {
            Ok(Value::String(s)) => s.to_str().map(|s| s.to_string()).unwrap_or_default(),
            Ok(Value::Integer(n)) => n.to_string(),
            Ok(Value::Number(n)) => n.to_string(),
            Ok(Value::Boolean(b)) => b.to_string(),
            _ => String::new(),
        };
        out.push_str(&value);
        rest = &rest[start + end + 1..];
    }
    out.push_str(rest);
    out
}
