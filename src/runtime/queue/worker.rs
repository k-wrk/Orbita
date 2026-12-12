//! The worker: reserves jobs, runs their handlers and records the outcome.
//!
//! * Handlers run as coroutines on one Lua state, up to `concurrency` at a time, so I/O-bound
//!   jobs overlap. A handler that computes without ever waiting occupies the whole process: run
//!   more processes for that (`ob worker` is meant to be run several times).
//! * Each job has a deadline (`timeout`): a handler that waits too long is dropped, and one that
//!   loops is stopped by a Luau interrupt. Its lease (timeout + 30 s) then lets another worker
//!   take the job if the process dies instead.
//! * On SIGTERM/SIGINT the worker stops taking jobs and gives the running ones `grace` seconds.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use mlua::{Lua, LuaSerdeExt, Result as LuaResult, Table, Value, VmState};
use tokio::task::JoinSet;

use super::job::{DEFAULT_QUEUE, Job, now_ms};
use super::{Outcome, QueueRuntime, flow, job_arguments, metrics};

#[derive(Clone, Debug)]
pub struct WorkerOptions {
    /// Queues in priority order.
    pub queues: Vec<String>,
    pub concurrency: usize,
    pub max_jobs: Option<usize>,
    /// Stop after this many seconds.
    pub max_time: Option<u64>,
    /// Pause between polls when nothing is ready, in milliseconds.
    pub sleep_ms: u64,
    pub stop_when_empty: bool,
    /// Seconds the running jobs get after a stop signal.
    pub grace: u64,
}

impl Default for WorkerOptions {
    fn default() -> Self {
        Self {
            queues: vec![DEFAULT_QUEUE.to_string()],
            concurrency: 1,
            max_jobs: None,
            max_time: None,
            sleep_ms: 1000,
            stop_when_empty: false,
            grace: 30,
        }
    }
}

impl WorkerOptions {
    pub fn from_lua(opts: Option<&Table>) -> LuaResult<Self> {
        let mut o = Self::default();
        let Some(t) = opts else {
            return Ok(o);
        };
        if let Value::String(s) = t.get::<Value>("queue")? {
            o.queues = s
                .to_str()?
                .split(',')
                .map(|q| q.trim().to_string())
                .filter(|q| !q.is_empty())
                .collect();
        }
        let num = |k: &str| -> LuaResult<Option<u64>> {
            Ok(match t.get::<Value>(k)? {
                Value::Integer(i) if i >= 0 => Some(i as u64),
                Value::Number(n) if n >= 0.0 => Some(n as u64),
                _ => None,
            })
        };
        if let Some(n) = num("concurrency")? {
            o.concurrency = (n as usize).max(1);
        }
        o.max_jobs = num("max_jobs")?.map(|n| n as usize);
        o.max_time = num("max_time")?;
        if let Some(n) = num("sleep")? {
            o.sleep_ms = n.max(1) * 1000;
        }
        if let Some(n) = num("sleep_ms")? {
            o.sleep_ms = n.max(1);
        }
        if let Some(n) = num("grace")? {
            o.grace = n;
        }
        o.stop_when_empty = matches!(t.get::<Value>("stop_when_empty")?, Value::Boolean(true));
        Ok(o)
    }
}

/// What a worker did, for the caller (and the tests).
#[derive(Debug, Default)]
pub struct WorkerReport {
    pub started: usize,
}

/// Job deadlines by coroutine, read by the Luau interrupt.
fn deadlines() -> &'static Mutex<HashMap<usize, Instant>> {
    static D: OnceLock<Mutex<HashMap<usize, Instant>>> = OnceLock::new();
    D.get_or_init(|| Mutex::new(HashMap::new()))
}

fn install_interrupt(lua: &Lua) {
    lua.set_interrupt(|lua| {
        let me = lua.current_thread().to_pointer() as usize;
        let expired = deadlines()
            .lock()
            .ok()
            .and_then(|d| d.get(&me).copied())
            .is_some_and(|deadline| Instant::now() > deadline);
        if expired {
            return Err(mlua::Error::RuntimeError(
                "job exceeded its timeout".to_string(),
            ));
        }
        Ok(VmState::Continue)
    });
}

fn log(lua: &Lua, level: &str, msg: &str, fields: serde_json::Value) {
    let call = || -> LuaResult<()> {
        let require: mlua::Function = lua.globals().get("require")?;
        let module: Table = require.call("ob:log")?;
        let f: mlua::Function = module.get(level)?;
        f.call::<()>((msg, lua.to_value(&fields)?))
    };
    if call().is_err() {
        eprintln!("[{level}] {msg} {fields}");
    }
}

/// Runs one reserved job to its outcome and tells the driver.
async fn run_job(lua: Lua, rt: Arc<QueueRuntime>, job: Job) {
    let started = Instant::now();
    let context: serde_json::Value = job
        .context
        .as_deref()
        .and_then(|c| serde_json::from_str(c).ok())
        .unwrap_or(serde_json::Value::Null);
    crate::runtime::context::with_task_context(async {
        if let serde_json::Value::Object(m) = &context {
            for (k, v) in m {
                crate::runtime::context::set_context_value(k.clone(), v.clone());
            }
        }
        let outcome = execute(&lua, &rt, &job).await;
        let took = started.elapsed();
        let fields = serde_json::json!({
            "job": job.name, "queue": job.queue, "attempt": job.attempts,
            "duration_ms": took.as_millis() as u64,
        });
        match &outcome {
            Outcome::Done(_) => log(&lua, "info", "job done", fields),
            Outcome::Requeue(secs) => {
                let mut f = fields;
                f["release_secs"] = (*secs).into();
                log(&lua, "info", "job put back by its middleware", f);
            }
            Outcome::Failed(e) => {
                let mut f = fields;
                f["error"] = serde_json::Value::String(e.clone());
                log(&lua, "warn", "job failed", f);
            }
        }
        if let Err(e) = rt.settle(&lua, &job, outcome, took) {
            // Most often the lease ran out and another worker owns the job now.
            log(
                &lua,
                "warn",
                "could not record the outcome",
                serde_json::json!({ "job": job.name, "error": e.to_string() }),
            );
        }
    })
    .await;
}

async fn execute(lua: &Lua, rt: &QueueRuntime, job: &Job) -> Outcome {
    let Some(def) = rt.definition(&job.name) else {
        return Outcome::Failed(format!("no handler registered for job '{}'", job.name));
    };
    let args = job_arguments(lua, job).and_then(|(payload, info)| {
        let thread = lua.create_thread(flow::runner(lua)?)?;
        Ok((thread, (def.handler, def.middleware, payload, info)))
    });
    let (thread, args) = match args {
        Ok(v) => v,
        Err(e) => return Outcome::Failed(e.to_string()),
    };
    let key = thread.to_pointer() as usize;
    let limit = Duration::from_secs(job.timeout.max(1));
    if let Ok(mut d) = deadlines().lock() {
        d.insert(key, Instant::now() + limit);
    }
    let fut = thread.into_async::<Value>(args);
    let outcome = match tokio::time::timeout(limit, fut).await {
        Ok(result) => Outcome::from_call(result),
        Err(_) => Outcome::Failed(format!("job timed out after {}s", job.timeout)),
    };
    if let Ok(mut d) = deadlines().lock() {
        d.remove(&key);
    }
    outcome
}

/// Removes old finished/failed jobs and refreshes the depth gauges.
fn maintain(lua: &Lua, rt: &QueueRuntime, queues: &[String], keep_done: u64, keep_failed: u64) {
    let now = now_ms();
    if rt.driver.capabilities().prune {
        let _ = rt.driver.prune(
            lua,
            now - (keep_done as i64) * 1000,
            now - (keep_failed as i64) * 1000,
        );
    }
    if rt.driver.capabilities().stats {
        for q in queues {
            if let Ok(st) = rt.driver.stats(lua, Some(q)) {
                metrics::measured(q, &st);
            }
        }
    }
}

pub async fn run(
    lua: &Lua,
    rt: Arc<QueueRuntime>,
    opts: WorkerOptions,
    retention: (u64, u64),
) -> LuaResult<WorkerReport> {
    install_interrupt(lua);
    let stop = Arc::new(AtomicBool::new(false));
    spawn_signal_listener(stop.clone());

    let begun = Instant::now();
    let mut set: JoinSet<()> = JoinSet::new();
    let mut report = WorkerReport::default();
    let mut last_maintenance = Instant::now() - Duration::from_secs(3600);

    log(
        lua,
        "info",
        "worker started",
        serde_json::json!({
            "driver": rt.driver.name(), "queues": opts.queues, "concurrency": opts.concurrency,
        }),
    );
    loop {
        while set.try_join_next().is_some() {}
        if stop.load(Ordering::Relaxed)
            || opts
                .max_time
                .is_some_and(|s| begun.elapsed().as_secs() >= s)
            || opts.max_jobs.is_some_and(|m| report.started >= m)
        {
            break;
        }
        if let Err(e) = rt.run_schedules(lua) {
            log(
                lua,
                "error",
                "could not run the schedules",
                serde_json::json!({ "error": e.to_string() }),
            );
        }
        if last_maintenance.elapsed() > Duration::from_secs(30) {
            maintain(lua, &rt, &opts.queues, retention.0, retention.1);
            last_maintenance = Instant::now();
        }

        let mut room = opts.concurrency.saturating_sub(set.len());
        if let Some(m) = opts.max_jobs {
            room = room.min(m - report.started);
        }
        let mut got = 0;
        if room > 0 {
            match rt.driver.reserve(lua, &opts.queues, room, None) {
                Ok(jobs) => {
                    got = jobs.len();
                    for job in jobs {
                        report.started += 1;
                        set.spawn(run_job(lua.clone(), rt.clone(), job));
                    }
                }
                Err(e) => {
                    log(
                        lua,
                        "error",
                        "could not reserve jobs",
                        serde_json::json!({ "error": e.to_string() }),
                    );
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
        if got > 0 {
            tokio::task::yield_now().await;
            continue;
        }
        if opts.stop_when_empty && set.is_empty() {
            break;
        }
        let nap = tokio::time::sleep(Duration::from_millis(opts.sleep_ms));
        if set.is_empty() {
            nap.await;
        } else {
            tokio::select! {
                _ = nap => {}
                _ = set.join_next() => {}
            }
        }
    }

    // Stop taking jobs; give the running ones the grace period.
    let grace = if stop.load(Ordering::Relaxed) {
        opts.grace
    } else {
        3600
    };
    let drained = tokio::time::timeout(Duration::from_secs(grace), async {
        while set.join_next().await.is_some() {}
    })
    .await;
    if drained.is_err() {
        log(
            lua,
            "warn",
            "jobs still running at the end of the grace period; their leases will expire",
            serde_json::json!({ "running": set.len() }),
        );
        set.abort_all();
    }
    log(
        lua,
        "info",
        "worker stopped",
        serde_json::json!({ "jobs": report.started }),
    );
    Ok(report)
}

#[cfg(unix)]
fn spawn_signal_listener(stop: Arc<AtomicBool>) {
    use tokio::signal::unix::{SignalKind, signal};
    tokio::spawn(async move {
        let (Ok(mut term), Ok(mut int)) = (
            signal(SignalKind::terminate()),
            signal(SignalKind::interrupt()),
        ) else {
            return;
        };
        tokio::select! {
            _ = term.recv() => {}
            _ = int.recv() => {}
        }
        stop.store(true, Ordering::Relaxed);
    });
}

#[cfg(not(unix))]
fn spawn_signal_listener(stop: Arc<AtomicBool>) {
    tokio::spawn(async move {
        let _ = tokio::signal::ctrl_c().await;
        stop.store(true, Ordering::Relaxed);
    });
}
