//! `ob:queue` — background jobs.
//!
//! A job has a stable name, options and a handler (`queue.define`); the application dispatches
//! it (`queue.dispatch`) and a worker runs it. Where jobs are stored is the driver's business
//! (`database` by default, in the application's own database).
//!
//! Delivery is **at least once**: a worker can die after the work and before the acknowledgement,
//! so a handler must be safe to run twice.

mod admin;
mod batch;
mod check;
mod database;
mod driver;
mod flow;
#[cfg(any(feature = "sqs", feature = "rabbitmq"))]
mod http_bridge;
mod job;
mod lua_driver;
mod metrics;
#[cfg(feature = "rabbitmq")]
mod rabbitmq;
#[cfg(feature = "redis")]
mod redis_driver;
#[cfg(feature = "redis")]
mod redis_scripts;
#[cfg(feature = "redis")]
mod redis_store;
#[cfg(feature = "sqs")]
mod sqs;
#[cfg(all(test, feature = "sqs"))]
mod sqs_mock;
mod testing;
pub mod worker;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use mlua::{
    Function, Lua, LuaSerdeExt, Result as LuaResult, Table, UserData, UserDataMethods, Value,
};

/// `ob queue <command>` (see `admin`).
pub fn admin_command(lua: &Lua, args: &[String]) -> anyhow::Result<()> {
    admin::command(lua, args)
}

/// Prometheus text for the queue (empty until this process touches one).
pub fn render_metrics() -> String {
    metrics::render()
}

pub use driver::{Capabilities, Driver, PushOutcome, QueueStats};
pub use job::{Job, JobId, JobOptions};

use crate::runtime::stdlib::RuntimeContext;
use job::{DEFAULT_QUEUE, DEFAULT_TIMEOUT, DEFAULT_TRIES, MAX_RESULT_BYTES, now_ms, retry_delay};

fn rt_err(msg: impl std::fmt::Display) -> mlua::Error {
    mlua::Error::RuntimeError(format!("ob:queue: {msg}"))
}

/// A job type registered with `queue.define`.
#[derive(Clone)]
struct Definition {
    opts: JobOptions,
    handler: Function,
    middleware: Vec<Function>,
}

/// Per Lua state: the driver in use and the job types defined so far.
pub struct QueueRuntime {
    driver: Arc<dyn Driver>,
    defs: Mutex<HashMap<String, Definition>>,
    project: std::path::PathBuf,
    schedules: Mutex<Vec<flow::Schedule>>,
    /// `[queue] store`, for drivers that cannot hold locks and counters themselves.
    extra_store: Option<Arc<dyn driver::Store>>,
}

fn runtime(lua: &Lua, ctx: &RuntimeContext) -> LuaResult<Arc<QueueRuntime>> {
    if let Some(existing) = lua.app_data_ref::<Arc<QueueRuntime>>() {
        return Ok(existing.clone());
    }
    let cfg = crate::config::AppConfig::load(&ctx.project_dir).queue;
    let driver: Arc<dyn Driver> = match cfg.driver.as_str() {
        "sync" => Arc::new(SyncDriver),
        #[cfg(feature = "rabbitmq")]
        "rabbitmq" => {
            ctx.permissions
                .check_net(&cfg.amqp_url)
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            Arc::new(rabbitmq::RabbitDriver::open(
                &cfg.amqp_url,
                &if cfg.prefix.is_empty() {
                    String::new()
                } else {
                    format!("{}.", cfg.prefix)
                },
            )?)
        }
        #[cfg(not(feature = "rabbitmq"))]
        "rabbitmq" => {
            return Err(rt_err(
                "queue driver 'rabbitmq' requires the 'rabbitmq' feature (rebuild with --features rabbitmq)",
            ));
        }
        #[cfg(feature = "sqs")]
        "sqs" => {
            let sqs_target = if cfg.sqs_endpoint.is_empty() {
                let region = if cfg.sqs_region.is_empty() {
                    std::env::var("AWS_REGION")
                        .or_else(|_| std::env::var("AWS_DEFAULT_REGION"))
                        .unwrap_or_else(|_| "us-east-1".into())
                } else {
                    cfg.sqs_region.clone()
                };
                format!("https://sqs.{region}.amazonaws.com")
            } else {
                cfg.sqs_endpoint.clone()
            };
            ctx.permissions
                .check_net(&sqs_target)
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            Arc::new(sqs::SqsDriver::open(sqs::SqsConfig {
                region: cfg.sqs_region.clone(),
                endpoint: cfg.sqs_endpoint.clone(),
                prefix: if cfg.prefix.is_empty() {
                    "orbita-".into()
                } else {
                    cfg.prefix.clone()
                },
            })?)
        }
        #[cfg(not(feature = "sqs"))]
        "sqs" => {
            return Err(rt_err(
                "queue driver 'sqs' requires the 'sqs' feature (rebuild with --features sqs)",
            ));
        }
        #[cfg(feature = "redis")]
        "redis" => {
            let all = crate::config::AppConfig::load(&ctx.project_dir);
            let url = [
                cfg.redis_url.as_str(),
                all.cache.url.as_str(),
                "redis://127.0.0.1/",
            ]
            .into_iter()
            .find(|u| !u.is_empty())
            .unwrap_or_default()
            .to_string();
            ctx.permissions
                .check_net(&url)
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            let secs = |raw: &str, default: u64| {
                crate::runtime::context::parse_duration_secs(raw).unwrap_or(default)
            };
            Arc::new(redis_driver::RedisDriver::open(
                &url,
                &cfg.prefix,
                secs(&cfg.keep_done, 86_400),
                secs(&cfg.keep_failed, 1_209_600),
            )?)
        }
        #[cfg(not(feature = "redis"))]
        "redis" => {
            return Err(rt_err(
                "queue driver 'redis' requires the 'redis' feature (rebuild with --features redis)",
            ));
        }
        "database" => {
            let access = if cfg.connection.is_empty() {
                crate::runtime::db::default_access(lua, ctx)?
            } else {
                crate::runtime::db::open_access(&cfg.connection, &ctx.permissions)?
            };
            Arc::new(database::DatabaseDriver::open(access)?)
        }
        other => custom_driver(lua, &cfg, other)?,
    };
    let driver_store = driver.store();
    let rt = Arc::new(QueueRuntime {
        driver,
        defs: Mutex::new(HashMap::new()),
        project: ctx.project_dir.clone(),
        schedules: Mutex::new(Vec::new()),
        extra_store: configured_store(lua, ctx, &cfg, driver_store.is_none())?,
    });
    lua.set_app_data(rt.clone());
    // Readiness (`/_orbita/ready`) asks the backend for the queue's depth. A driver written in Lua
    // belongs to its Lua state and cannot be asked from another thread, so it has no probe.
    if matches!(rt.driver.name(), "database" | "redis" | "sqs" | "rabbitmq") {
        let driver = rt.driver.clone();
        crate::runtime::health::register("queue", move || {
            driver
                .stats(&Lua::new(), None)
                .map(|_| ())
                .map_err(|e| e.to_string())
        });
    }
    Ok(rt)
}

/// Custom drivers registered in this Lua state with `queue.register_driver`.
#[derive(Default)]
struct CustomDrivers(Mutex<HashMap<String, mlua::Table>>);

/// A driver written in Lua: `[queue] driver_module` is `require`d so that it can call
/// `queue.register_driver(name, {...})`, then the registered `name` is used.
fn custom_driver(
    lua: &Lua,
    cfg: &crate::queue_config::QueueConfig,
    name: &str,
) -> LuaResult<Arc<dyn Driver>> {
    let find = |lua: &Lua| {
        lua.app_data_ref::<CustomDrivers>()
            .and_then(|c| c.0.lock().ok().and_then(|m| m.get(name).cloned()))
    };
    if find(lua).is_none() && !cfg.driver_module.is_empty() {
        let require: mlua::Function = lua.globals().get("require")?;
        require.call::<Value>(cfg.driver_module.as_str())?;
    }
    match find(lua) {
        Some(api) => Ok(Arc::new(lua_driver::LuaDriver::new(name, api)?)),
        None => Err(rt_err(format!(
            "unknown queue driver \"{name}\" ([queue] driver); available: database, redis, sqs, rabbitmq, sync{}",
            if cfg.driver_module.is_empty() {
                ", or one registered by a module named in [queue] driver_module".to_string()
            } else {
                format!(
                    " (the module \"{}\" did not call queue.register_driver(\"{name}\", ...))",
                    cfg.driver_module
                )
            }
        ))),
    }
}

/// The store named in `[queue] store`, when the driver has none of its own.
fn configured_store(
    lua: &Lua,
    ctx: &RuntimeContext,
    cfg: &crate::queue_config::QueueConfig,
    needed: bool,
) -> LuaResult<Option<Arc<dyn driver::Store>>> {
    if !needed {
        return Ok(None);
    }
    Ok(match cfg.store.as_str() {
        "" => None,
        "database" => {
            let access = crate::runtime::db::default_access(lua, ctx)?;
            database::DatabaseDriver::open(access)?.store()
        }
        #[cfg(feature = "redis")]
        "redis" => {
            let all = crate::config::AppConfig::load(&ctx.project_dir);
            let url = [
                cfg.redis_url.as_str(),
                all.cache.url.as_str(),
                "redis://127.0.0.1/",
            ]
            .into_iter()
            .find(|u| !u.is_empty())
            .unwrap_or_default();
            Some(redis_store::RedisStore::open(url, &cfg.prefix)? as Arc<dyn driver::Store>)
        }
        #[cfg(not(feature = "redis"))]
        "redis" => {
            return Err(rt_err(
                "[queue] store 'redis' requires the 'redis' feature (rebuild with --features redis)",
            ));
        }
        other => {
            return Err(rt_err(format!(
                "unknown [queue] store \"{other}\"; available: database, redis"
            )));
        }
    })
}

/// A runtime on a driver chosen by the caller (the 0.9.5 `queue.open(path)`).
fn runtime_on(driver: Arc<dyn Driver>, project: std::path::PathBuf) -> Arc<QueueRuntime> {
    Arc::new(QueueRuntime {
        driver,
        defs: Mutex::new(HashMap::new()),
        project,
        schedules: Mutex::new(Vec::new()),
        extra_store: None,
    })
}

fn payload_json(value: &Value) -> LuaResult<String> {
    serde_json::to_string(value).map_err(|e| {
        rt_err(format!(
            "the payload must be plain data (tables, strings, numbers, booleans): {e}"
        ))
    })
}

/// `[queue] driver = "sync"`: nothing is stored, `dispatch` runs the job in the caller.
struct SyncDriver;

impl Driver for SyncDriver {
    fn name(&self) -> &str {
        "sync"
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }
    fn push(&self, _: &Lua, _: &Job) -> LuaResult<PushOutcome> {
        Ok(PushOutcome::Pushed(JobId::Int(0)))
    }
    fn reserve(&self, _: &Lua, _: &[String], _: usize, _: Option<u64>) -> LuaResult<Vec<Job>> {
        Ok(Vec::new())
    }
    fn ack(&self, _: &Lua, _: &Job, _: Option<&str>) -> LuaResult<()> {
        Ok(())
    }
    fn release(&self, _: &Lua, _: &Job, _: u64, _: &str) -> LuaResult<()> {
        Ok(())
    }
    fn fail(&self, _: &Lua, _: &Job, _: &str) -> LuaResult<()> {
        Ok(())
    }
    fn stats(&self, _: &Lua, _: Option<&str>) -> LuaResult<QueueStats> {
        Ok(QueueStats::default())
    }
    #[cfg(test)]
    fn reset_for_tests(&self, _: &Lua) -> LuaResult<()> {
        Ok(())
    }
}

impl QueueRuntime {
    /// Locks and counters: the driver's own, or the configured store.
    fn store(&self) -> Option<Arc<dyn driver::Store>> {
        self.driver.store().or_else(|| self.extra_store.clone())
    }

    fn definition(&self, name: &str) -> Option<Definition> {
        self.defs.lock().ok()?.get(name).cloned()
    }

    fn build_job(&self, name: &str, payload: String, call: &JobOptions) -> LuaResult<Job> {
        let merged = match self.definition(name) {
            Some(def) => def.opts.merged(call),
            None => call.clone(),
        };
        let delay = merged.delay.unwrap_or(0);
        if let Some(max) = self.driver.capabilities().delay_max
            && delay > max
        {
            return Err(rt_err(format!(
                "the \"{}\" driver cannot delay a job for more than {max} seconds (asked for {delay})",
                self.driver.name()
            )));
        }
        let context = {
            let mut m = serde_json::Map::new();
            for key in ["request_id", "trace_id"] {
                if let Some(v) = crate::runtime::context::get_context_value(key) {
                    m.insert(key.into(), v);
                }
            }
            (!m.is_empty()).then(|| serde_json::Value::Object(m).to_string())
        };
        let now = now_ms();
        Ok(Job {
            id: None,
            name: name.to_string(),
            queue: merged.queue.unwrap_or_else(|| DEFAULT_QUEUE.to_string()),
            payload,
            attempts: 0,
            tries: merged.tries.unwrap_or(DEFAULT_TRIES),
            backoff: merged.backoff.unwrap_or_default(),
            timeout: merged.timeout.unwrap_or(DEFAULT_TIMEOUT),
            available_at: now + (delay as i64) * 1000,
            unique_key: merged.unique_key,
            unique_for: merged.unique_for,
            chain: None,
            on_failure: None,
            context,
            created_at: now,
            reservation: None,
        })
    }

    /// Runs one reserved job with `handler` and records the outcome with the driver.
    /// Returns whether the handler succeeded.
    fn run(&self, lua: &Lua, job: &Job, def: Option<(Function, Vec<Function>)>) -> LuaResult<bool> {
        let started = std::time::Instant::now();
        // A cancelled batch (or one that already failed) does not run the rest of its jobs.
        if self.batch_cancelled(lua, job) {
            self.driver.ack(lua, job, None)?;
            self.batch_progress(lua, job, batch::Result::Skipped)?;
            metrics::finished(&job.queue, "skipped", started.elapsed());
            return Ok(false);
        }
        let outcome = match def {
            Some((handler, middleware)) => {
                let (payload, info) = job_arguments(lua, job)?;
                let runner = flow::runner(lua)?;
                Outcome::from_call(runner.call::<Value>((handler, middleware, payload, info)))
            }
            None => Outcome::Failed(format!("no handler registered for job '{}'", job.name)),
        };
        self.settle(lua, job, outcome, started.elapsed())
    }

    /// Records the outcome of a job with the driver: acknowledge it, schedule its retry, or fail it.
    /// Returns whether the handler succeeded.
    fn settle(
        &self,
        lua: &Lua,
        job: &Job,
        outcome: Outcome,
        took: std::time::Duration,
    ) -> LuaResult<bool> {
        match outcome {
            Outcome::Done(value) => {
                let result = serde_json::to_string(&value)
                    .ok()
                    .filter(|s| s != "null" && s.len() <= MAX_RESULT_BYTES);
                // The next job of a chain is queued before this one is acknowledged: a crash in
                // between runs this job twice, never loses the chain.
                self.next_in_chain(lua, job)?;
                self.driver.ack(lua, job, result.as_deref())?;
                self.release_unique(lua, job);
                self.batch_progress(lua, job, batch::Result::Done)?;
                metrics::finished(&job.queue, "done", took);
                Ok(true)
            }
            Outcome::Requeue(delay) => {
                self.driver.requeue(lua, job, delay)?;
                metrics::finished(&job.queue, "requeued", took);
                Ok(false)
            }
            Outcome::Failed(msg) => {
                if job.attempts >= job.tries {
                    self.driver.fail(lua, job, &msg)?;
                    self.release_unique(lua, job);
                    self.notify_failure(lua, job, &msg);
                    self.batch_progress(lua, job, batch::Result::Failed(msg.clone()))?;
                    metrics::finished(&job.queue, "failed", took);
                } else {
                    let delay = retry_delay(&job.backoff, job.attempts);
                    self.driver.release(lua, job, delay, &msg)?;
                    metrics::finished(&job.queue, "retried", took);
                }
                Ok(false)
            }
        }
    }

    /// Reserves and runs up to `limit` jobs from `queues`; returns (succeeded, total).
    fn work(
        &self,
        lua: &Lua,
        queues: &[String],
        limit: usize,
        handlers: Option<&Table>,
    ) -> LuaResult<(usize, usize)> {
        let jobs = self.driver.reserve(lua, queues, limit, None)?;
        let total = jobs.len();
        let mut ok = 0;
        for job in &jobs {
            let def = match handlers {
                Some(t) => t
                    .get::<Option<Function>>(job.name.as_str())
                    .ok()
                    .flatten()
                    .map(|h| (h, Vec::new())),
                None => self
                    .definition(&job.name)
                    .map(|d| (d.handler, d.middleware)),
            };
            if self.run(lua, job, def)? {
                ok += 1;
            }
        }
        Ok((ok, total))
    }

    fn dispatch(
        &self,
        lua: &Lua,
        name: &str,
        payload: &Value,
        call: &JobOptions,
    ) -> LuaResult<Option<JobId>> {
        let job = self.build_job(name, payload_json(payload)?, call)?;
        self.enqueue(lua, job)
    }

    /// Stores `job`: honours `unique_key`, and `queue.fake()`.
    fn enqueue(&self, lua: &Lua, job: Job) -> LuaResult<Option<JobId>> {
        if let Some(id) = testing::record(&self.project, &job) {
            return Ok(Some(id));
        }
        if let Some(key) = &job.unique_key {
            let store = self.store().ok_or_else(|| {
                rt_err(format!(
                    "unique_key needs a store and the \"{}\" driver has none; set [queue] store",
                    self.driver.name()
                ))
            })?;
            let ttl = job.unique_for.unwrap_or(86_400);
            if !store.acquire(lua, &flow::unique_lock(&job.name, key), ttl)? {
                return Ok(None);
            }
        }
        // A broker cannot join the application's transaction: the job is sent once the
        // transaction commits, and dropped if it rolls back.
        if !self.driver.transactional() && crate::runtime::db::in_default_transaction(lua) {
            let mut job = job;
            let id = JobId::Str(crate::runtime::request_id::generate());
            job.id = Some(id.clone());
            let (driver, sent) = (self.driver.clone(), job.clone());
            let (store, key) = (
                self.store(),
                job.unique_key
                    .clone()
                    .map(|k| flow::unique_lock(&job.name, &k)),
            );
            crate::runtime::db::after_transaction(
                lua,
                Box::new(move |lua| driver.push(lua, &sent).map(|_| ())),
                Box::new(move |lua| match (store, key) {
                    (Some(s), Some(k)) => s.release(lua, &k),
                    _ => Ok(()),
                }),
            );
            return Ok(Some(id));
        }
        match self.driver.push(lua, &job) {
            Ok(PushOutcome::Pushed(id)) => Ok(Some(id)),
            Ok(PushOutcome::Duplicate) => Ok(None),
            Err(e) => {
                self.release_unique(lua, &job);
                Err(e)
            }
        }
    }

    fn release_unique(&self, lua: &Lua, job: &Job) {
        if let (Some(key), Some(store)) = (&job.unique_key, self.store()) {
            let _ = store.release(lua, &flow::unique_lock(&job.name, key));
        }
    }
}

/// What came of running a job.
pub enum Outcome {
    Done(Value),
    Failed(String),
    /// A middleware declined to run the job now: put it back after this many seconds.
    Requeue(u64),
}

/// The payload and the `job` table a handler receives.
fn job_arguments(lua: &Lua, job: &Job) -> LuaResult<(Value, Table)> {
    let payload: serde_json::Value =
        serde_json::from_str(&job.payload).unwrap_or(serde_json::Value::Null);
    let info = lua.create_table()?;
    if let Some(id) = &job.id {
        info.set("id", id.to_lua(lua)?)?;
    }
    info.set("name", job.name.as_str())?;
    info.set("queue", job.queue.as_str())?;
    info.set("attempt", job.attempts)?;
    info.set("tries", job.tries)?;
    Ok((lua.to_value(&payload)?, info))
}

fn stats_table(lua: &Lua, st: &QueueStats) -> LuaResult<Table> {
    let t = lua.create_table()?;
    t.set("pending", st.pending)?;
    t.set("running", st.running)?;
    t.set("done", st.done)?;
    t.set("failed", st.failed)?;
    t.set("oldest_age", st.oldest_age)?;
    Ok(t)
}

fn queue_list(opts: Option<&Table>) -> LuaResult<Vec<String>> {
    Ok(match opts.map(|o| o.get::<Value>("queue")).transpose()? {
        Some(Value::String(s)) => s
            .to_str()?
            .split(',')
            .map(|q| q.trim().to_string())
            .filter(|q| !q.is_empty())
            .collect(),
        _ => vec![DEFAULT_QUEUE.to_string()],
    })
}

/// What `queue.open()` hands back: the 0.9.5 API (`push`, `process_once`, `stats`).
struct LegacyQueue {
    rt: Arc<QueueRuntime>,
}

impl UserData for LegacyQueue {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method(
            "push",
            |lua, this, (name, payload, opts): (String, Value, Option<Table>)| {
                let call = JobOptions::from_lua(opts.as_ref())?;
                match this.rt.dispatch(lua, &name, &payload, &call)? {
                    Some(id) => id.to_lua(lua),
                    None => Ok(Value::Nil),
                }
            },
        );
        methods.add_method(
            "process_once",
            |lua, this, (handlers, opts): (Table, Option<Table>)| {
                let limit = opts
                    .as_ref()
                    .and_then(|o| o.get::<usize>("limit").ok())
                    .unwrap_or(10)
                    .clamp(1, 500);
                let (ok, _) =
                    this.rt
                        .work(lua, &queue_list(opts.as_ref())?, limit, Some(&handlers))?;
                Ok(ok)
            },
        );
        methods.add_method("stats", |lua, this, queue: Option<String>| {
            let q = queue.unwrap_or_else(|| DEFAULT_QUEUE.to_string());
            stats_table(lua, &this.rt.driver.stats(lua, Some(&q))?)
        });
    }
}

pub fn build_queue_module(lua: &Lua, ctx: RuntimeContext) -> LuaResult<Table> {
    let t = lua.create_table()?;

    // queue.register_driver(name, api)
    t.set(
        "register_driver",
        lua.create_function(|lua, (name, api): (String, Table)| {
            // Fail at registration, not at the first job, on a driver missing a required function.
            lua_driver::LuaDriver::new(&name, api.clone())?;
            if lua.app_data_ref::<CustomDrivers>().is_none() {
                lua.set_app_data(CustomDrivers::default());
            }
            let reg = lua.app_data_ref::<CustomDrivers>().expect("just set");
            reg.0
                .lock()
                .map_err(|_| rt_err("driver registry poisoned"))?
                .insert(name, api);
            Ok(())
        })?,
    )?;

    // queue.define(name, opts, handler)
    let c = ctx.clone();
    t.set(
        "define",
        lua.create_function(
            move |lua, (name, opts, handler): (String, Value, Option<Function>)| {
                let (opts, handler) = match (opts, handler) {
                    (Value::Function(f), None) => (None, f),
                    (Value::Table(t), Some(f)) => (Some(t), f),
                    (Value::Nil, Some(f)) => (None, f),
                    _ => {
                        return Err(rt_err(
                            "queue.define(name, options, handler) needs a handler function",
                        ));
                    }
                };
                let middleware = flow::middleware_from(opts.as_ref())?;
                let opts = JobOptions::from_lua(opts.as_ref())?;
                let rt = runtime(lua, &c)?;
                rt.defs
                    .lock()
                    .map_err(|_| rt_err("definitions lock poisoned"))?
                    .insert(
                        name,
                        Definition {
                            opts,
                            handler,
                            middleware,
                        },
                    );
                Ok(())
            },
        )?,
    )?;

    // queue.dispatch(name, payload, opts) -> id | nil (nil: unique_key matched a waiting job)
    let c = ctx.clone();
    t.set(
        "dispatch",
        lua.create_function(
            move |lua, (name, payload, opts): (String, Value, Option<Table>)| {
                let call = JobOptions::from_lua(opts.as_ref())?;
                let rt = runtime(lua, &c)?;
                if rt.driver.name() == "sync" {
                    return run_inline(lua, &rt, &name, &payload);
                }
                match rt.dispatch(lua, &name, &payload, &call)? {
                    Some(id) => id.to_lua(lua),
                    None => Ok(Value::Nil),
                }
            },
        )?,
    )?;

    // queue.stats(queue?) / queue.status(id)
    let c = ctx.clone();
    t.set(
        "stats",
        lua.create_function(move |lua, queue: Option<String>| {
            let rt = runtime(lua, &c)?;
            stats_table(lua, &rt.driver.stats(lua, queue.as_deref())?)
        })?,
    )?;
    let c = ctx.clone();
    t.set(
        "status",
        lua.create_function(move |lua, id: Value| {
            let rt = runtime(lua, &c)?;
            let id = JobId::from_lua(&id).ok_or_else(|| rt_err("queue.status(id): bad id"))?;
            let Some(st) = rt.driver.status(lua, &id)? else {
                return Ok(Value::Nil);
            };
            let out = lua.create_table()?;
            out.set("id", st.id.to_lua(lua)?)?;
            out.set("name", st.name)?;
            out.set("queue", st.queue)?;
            out.set("status", st.status)?;
            out.set("attempts", st.attempts)?;
            out.set("tries", st.tries)?;
            out.set("enqueued_at", st.created_at)?;
            out.set("started_at", st.started_at)?;
            out.set("finished_at", st.finished_at)?;
            out.set("last_error", st.last_error)?;
            if let Some(r) = st.result
                && let Ok(v) = serde_json::from_str::<serde_json::Value>(&r)
            {
                out.set("result", lua.to_value(&v)?)?;
            }
            Ok(Value::Table(out))
        })?,
    )?;

    // queue.drain(opts?) -> number of jobs run now, in this process (tests, scripts)
    let c = ctx.clone();
    t.set(
        "drain",
        lua.create_function(move |lua, opts: Option<Table>| {
            let rt = runtime(lua, &c)?;
            let queues = queue_list(opts.as_ref())?;
            let mut ran = 0;
            // A job that fails and is retried later is not ready again, so this ends.
            loop {
                let (_, n) = rt.work(lua, &queues, 1, None)?;
                if n == 0 {
                    return Ok(ran);
                }
                ran += n;
            }
        })?,
    )?;

    // The 0.9.5 API: queue.open(path?) -> object with push / process_once / stats.
    let c = ctx.clone();
    t.set(
        "open",
        lua.create_function(move |lua, path: Option<String>| {
            let access = match path {
                Some(p) => crate::runtime::db::open_access(&p, &c.permissions)?,
                None => crate::runtime::db::default_access(lua, &c)?,
            };
            let driver = Arc::new(database::DatabaseDriver::open(access)?);
            lua.create_userdata(LegacyQueue {
                rt: runtime_on(driver, c.project_dir.clone()),
            })
        })?,
    )?;

    // queue.work(opts?): the worker loop, for scripts that want to run it themselves.
    // `ob worker` calls this after loading the project's job definitions.
    let c = ctx.clone();
    t.set(
        "work",
        lua.create_async_function(move |lua, opts: Option<Table>| {
            let c = c.clone();
            async move {
                let rt = runtime(&lua, &c)?;
                let options = worker::WorkerOptions::from_lua(opts.as_ref())?;
                let cfg = crate::config::AppConfig::load(&c.project_dir).queue;
                let keep = |raw: &str, default: u64| {
                    crate::runtime::context::parse_duration_secs(raw).unwrap_or(default)
                };
                let retention = (
                    keep(&cfg.keep_done, 86_400),
                    keep(&cfg.keep_failed, 1_209_600),
                );
                let report = worker::run(&lua, rt, options, retention).await?;
                Ok(report.started)
            }
        })?,
    )?;

    admin::install(lua, &t, &ctx)?;
    flow::install(lua, &t, &ctx)?;
    batch::install(lua, &t, &ctx)?;
    testing::install(lua, &t, &ctx.project_dir)?;
    Ok(t)
}

/// The `sync` driver: the job runs inside `dispatch`, in the caller's process, and its error
/// (if any) reaches the caller.
fn run_inline(lua: &Lua, rt: &QueueRuntime, name: &str, payload: &Value) -> LuaResult<Value> {
    let handler = rt
        .definition(name)
        .ok_or_else(|| rt_err(format!("no job named '{name}' is defined (queue.define)")))?
        .handler;
    let json: serde_json::Value = serde_json::from_str(&payload_json(payload)?)
        .map_err(|e| rt_err(format!("payload: {e}")))?;
    let info = lua.create_table()?;
    info.set("name", name)?;
    info.set("attempt", 1)?;
    handler.call::<Value>((lua.to_value(&json)?, info))
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_lua;
