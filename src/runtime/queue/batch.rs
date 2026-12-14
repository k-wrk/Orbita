//! Batches: a group of jobs that is watched as one.
//!
//! ```lua
//! local id = queue.batch({
//!     { "import_row", { row = 1 } },
//!     { "import_row", { row = 2 }, { queue = "imports" } },
//! }, { name = "import", on_success = "import_done", on_failure = "import_failed", on_finish = "cleanup" })
//! queue.batch_status(id)   -- { total, done, failed, pending, finished, cancelled }
//! queue.cancel_batch(id)
//! ```
//!
//! The configuration travels inside each job (`context.batch`); the counters live in the store
//! (`database`, `redis` or the one named in `[queue] store`), each change an atomic `add`.
//! `on_failure` runs once, on the first job that fails for good, and unless `allow_failures` is set the
//! rest of the batch is skipped. `on_success` runs once when every job succeeded; `on_finish` once when
//! every job has finished or been skipped. The callbacks are jobs that receive
//! `{ batch, name, total, failed, error? }`.

use mlua::{Lua, Result as LuaResult, Table, Value};
use serde::{Deserialize, Serialize};

use super::job::{Job, JobOptions};
use super::{QueueRuntime, rt_err, runtime};
use crate::runtime::stdlib::RuntimeContext;

/// How long the counters of a batch are kept after the last change.
const TTL: u64 = 7 * 86_400;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Config {
    id: String,
    name: String,
    total: i64,
    #[serde(default)]
    then: Option<String>,
    #[serde(default)]
    catch: Option<String>,
    #[serde(default)]
    finally: Option<String>,
    #[serde(default)]
    allow_failures: bool,
}

pub(super) enum Result {
    Done,
    Failed(String),
    Skipped,
}

fn key(id: &str, what: &str) -> String {
    format!("batch:{id}:{what}")
}

pub(super) fn config_of(job: &Job) -> Option<Config> {
    let ctx: serde_json::Value = serde_json::from_str(job.context.as_deref()?).ok()?;
    serde_json::from_value(ctx.get("batch")?.clone()).ok()
}

impl QueueRuntime {
    fn batch_store(&self) -> LuaResult<std::sync::Arc<dyn super::driver::Store>> {
        self.store().ok_or_else(|| {
            rt_err(format!(
                "batches need a store and the \"{}\" driver has none; set [queue] store",
                self.driver.name()
            ))
        })
    }

    /// Whether the rest of the batch `job` belongs to should be skipped.
    pub(super) fn batch_cancelled(&self, lua: &Lua, job: &Job) -> bool {
        let Some(cfg) = config_of(job) else {
            return false;
        };
        self.batch_store()
            .and_then(|s| s.get(lua, &key(&cfg.id, "cancelled")))
            .is_ok_and(|n| n > 0)
    }

    /// Counts the end of a job of a batch and runs the callbacks that are due.
    pub(super) fn batch_progress(&self, lua: &Lua, job: &Job, result: Result) -> LuaResult<()> {
        let Some(cfg) = config_of(job) else {
            return Ok(());
        };
        let store = self.batch_store()?;
        // At-least-once delivery: a job that ran twice is counted once.
        let who = job.id.as_ref().map(|i| i.text()).unwrap_or_default();
        if !who.is_empty() && !store.acquire(lua, &key(&cfg.id, &format!("counted:{who}")), TTL)? {
            return Ok(());
        }
        if let Result::Failed(error) = &result {
            let failed = store.add(lua, &key(&cfg.id, "failed"), 1, TTL)?;
            if failed == 1 {
                if !cfg.allow_failures {
                    store.add(lua, &key(&cfg.id, "cancelled"), 1, TTL)?;
                }
                if let Some(name) = &cfg.catch
                    && store.acquire(lua, &key(&cfg.id, "catch"), TTL)?
                {
                    self.batch_callback(
                        lua,
                        &cfg,
                        name,
                        &serde_json::json!({ "error": error }),
                        failed,
                    );
                }
            }
        }
        let finished = store.add(lua, &key(&cfg.id, "finished"), 1, TTL)?;
        if finished >= cfg.total && store.acquire(lua, &key(&cfg.id, "final"), TTL)? {
            let failed = store.get(lua, &key(&cfg.id, "failed"))?;
            let cancelled = store.get(lua, &key(&cfg.id, "cancelled"))?;
            if failed == 0
                && cancelled == 0
                && let Some(name) = &cfg.then
            {
                self.batch_callback(lua, &cfg, name, &serde_json::json!({}), 0);
            }
            if let Some(name) = &cfg.finally {
                self.batch_callback(lua, &cfg, name, &serde_json::json!({}), failed);
            }
        }
        Ok(())
    }

    fn batch_callback(
        &self,
        lua: &Lua,
        cfg: &Config,
        name: &str,
        extra: &serde_json::Value,
        failed: i64,
    ) {
        let mut payload = serde_json::json!({
            "batch": cfg.id, "name": cfg.name, "total": cfg.total, "failed": failed,
        });
        if let (Some(p), Some(e)) = (payload.as_object_mut(), extra.as_object()) {
            p.extend(e.clone());
        }
        if let Ok(job) = self.build_job(name, payload.to_string(), &JobOptions::default()) {
            let _ = self.enqueue(lua, job);
        }
    }
}

fn option_name(opts: &Table, k: &str) -> LuaResult<Option<String>> {
    match opts.get::<Value>(k)? {
        Value::Nil => Ok(None),
        Value::String(s) => Ok(Some(s.to_str()?.to_string())),
        _ => Err(rt_err(format!(
            "queue.batch: {k} must be the name of a job"
        ))),
    }
}

pub fn install(lua: &Lua, t: &Table, ctx: &RuntimeContext) -> LuaResult<()> {
    let c = ctx.clone();
    t.set(
        "batch",
        lua.create_function(move |lua, (jobs, opts): (Table, Option<Table>)| {
            let rt = runtime(lua, &c)?;
            let store = rt.batch_store()?;
            let id = crate::runtime::request_id::generate();
            let mut built = Vec::new();
            for item in jobs.sequence_values::<Table>() {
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
                if call.unique_key.is_some() {
                    return Err(rt_err(
                        "queue.batch: a job of a batch cannot have a unique_key",
                    ));
                }
                let payload = serde_json::to_string(&payload)
                    .map_err(|e| rt_err(format!("batch payload must be plain data: {e}")))?;
                built.push(rt.build_job(&name, payload, &call)?);
            }
            if built.is_empty() {
                return Err(rt_err("queue.batch needs at least one job"));
            }
            let get = |k: &str| {
                opts.as_ref()
                    .map(|o| option_name(o, k))
                    .transpose()
                    .map(Option::flatten)
            };
            let cfg = Config {
                id: id.clone(),
                name: match opts.as_ref().map(|o| o.get::<Value>("name")).transpose()? {
                    Some(Value::String(s)) => s.to_str()?.to_string(),
                    _ => String::new(),
                },
                total: built.len() as i64,
                then: get("on_success")?,
                catch: get("on_failure")?,
                finally: get("on_finish")?,
                allow_failures: matches!(
                    opts.as_ref()
                        .map(|o| o.get::<Value>("allow_failures"))
                        .transpose()?,
                    Some(Value::Boolean(true))
                ),
            };
            store.add(lua, &key(&id, "total"), cfg.total, TTL)?;
            let batch = serde_json::to_value(&cfg).map_err(|e| rt_err(e.to_string()))?;
            for mut job in built {
                let mut ctx: serde_json::Value = job
                    .context
                    .as_deref()
                    .and_then(|c| serde_json::from_str(c).ok())
                    .unwrap_or_else(|| serde_json::json!({}));
                ctx["batch"] = batch.clone();
                job.context = Some(ctx.to_string());
                rt.enqueue(lua, job)?;
            }
            Ok(id)
        })?,
    )?;

    let c = ctx.clone();
    t.set(
        "batch_status",
        lua.create_function(move |lua, id: String| {
            let rt = runtime(lua, &c)?;
            let store = rt.batch_store()?;
            let total = store.get(lua, &key(&id, "total"))?;
            if total == 0 {
                return Ok(Value::Nil);
            }
            let finished = store.get(lua, &key(&id, "finished"))?;
            let failed = store.get(lua, &key(&id, "failed"))?;
            let out = lua.create_table()?;
            out.set("id", id.as_str())?;
            out.set("total", total)?;
            out.set("done", (finished - failed).max(0))?;
            out.set("failed", failed)?;
            out.set("pending", (total - finished).max(0))?;
            out.set("finished", finished >= total)?;
            out.set("cancelled", store.get(lua, &key(&id, "cancelled"))? > 0)?;
            Ok(Value::Table(out))
        })?,
    )?;

    let c = ctx.clone();
    t.set(
        "cancel_batch",
        lua.create_function(move |lua, id: String| {
            let rt = runtime(lua, &c)?;
            rt.batch_store()?.add(lua, &key(&id, "cancelled"), 1, TTL)?;
            Ok(())
        })?,
    )?;
    Ok(())
}
