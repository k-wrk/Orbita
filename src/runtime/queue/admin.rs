//! Operating the queue from Lua and from `ob queue`: failed jobs, pruning, pause and resume.

use std::sync::Arc;

use mlua::{Lua, Result as LuaResult, Table, Value};

use super::driver::JobStatus;
use super::job::{JobId, now_ms};
use super::{QueueRuntime, rt_err, runtime};
use crate::runtime::stdlib::RuntimeContext;

fn status_table(lua: &Lua, st: &JobStatus) -> LuaResult<Table> {
    let t = lua.create_table()?;
    t.set("id", st.id.to_lua(lua)?)?;
    t.set("name", st.name.as_str())?;
    t.set("queue", st.queue.as_str())?;
    t.set("status", st.status.as_str())?;
    t.set("attempts", st.attempts)?;
    t.set("tries", st.tries)?;
    t.set("enqueued_at", st.created_at)?;
    t.set("started_at", st.started_at)?;
    t.set("finished_at", st.finished_at)?;
    t.set("last_error", st.last_error.as_deref())?;
    Ok(t)
}

fn retention(ctx: &RuntimeContext) -> (u64, u64) {
    let cfg = crate::config::AppConfig::load(&ctx.project_dir).queue;
    let keep = |raw: &str, default: u64| {
        crate::runtime::context::parse_duration_secs(raw).unwrap_or(default)
    };
    (
        keep(&cfg.keep_done, 86_400),
        keep(&cfg.keep_failed, 1_209_600),
    )
}

pub fn install(lua: &Lua, t: &Table, ctx: &RuntimeContext) -> LuaResult<()> {
    // queue.failed(limit?) -> list of failed jobs, newest first
    let c = ctx.clone();
    t.set(
        "failed",
        lua.create_function(move |lua, limit: Option<usize>| {
            let rt = runtime(lua, &c)?;
            let out = lua.create_table()?;
            for (i, st) in rt
                .driver
                .failed(lua, limit.unwrap_or(50))?
                .iter()
                .enumerate()
            {
                out.raw_set(i + 1, status_table(lua, st)?)?;
            }
            Ok(out)
        })?,
    )?;
    // queue.retry(id | "all") -> how many were put back
    let c = ctx.clone();
    t.set(
        "retry",
        lua.create_function(move |lua, id: Value| {
            let rt = runtime(lua, &c)?;
            match &id {
                Value::String(s) if s.to_str()? == "all" => rt.driver.retry(lua, None),
                other => {
                    let id = JobId::from_lua(other)
                        .ok_or_else(|| rt_err("queue.retry(id | \"all\")"))?;
                    rt.driver.retry(lua, Some(&id))
                }
            }
        })?,
    )?;
    let c = ctx.clone();
    t.set(
        "forget",
        lua.create_function(move |lua, id: Value| {
            let rt = runtime(lua, &c)?;
            let id = JobId::from_lua(&id).ok_or_else(|| rt_err("queue.forget(id)"))?;
            rt.driver.forget(lua, &id)
        })?,
    )?;
    let c = ctx.clone();
    t.set(
        "flush",
        lua.create_function(move |lua, ()| runtime(lua, &c)?.driver.flush(lua))?,
    )?;
    // queue.prune({ done = "1d", failed = "14d" }?) -> how many were removed
    let c = ctx.clone();
    t.set(
        "prune",
        lua.create_function(move |lua, opts: Option<Table>| {
            let rt = runtime(lua, &c)?;
            let (mut done, mut failed) = retention(&c);
            if let Some(o) = &opts {
                for (key, slot) in [("done", &mut done), ("failed", &mut failed)] {
                    if let Value::String(s) = o.get::<Value>(key)? {
                        *slot = crate::runtime::context::parse_duration_secs(&s.to_str()?)
                            .map_err(|e| rt_err(format!("prune {key}: {e}")))?;
                    } else if let Value::Integer(n) = o.get::<Value>(key)? {
                        *slot = n.max(0) as u64;
                    }
                }
            }
            let now = now_ms();
            rt.driver.prune(
                lua,
                now - (done as i64) * 1000,
                now - (failed as i64) * 1000,
            )
        })?,
    )?;
    for (name, paused) in [("pause", true), ("resume", false)] {
        let c = ctx.clone();
        t.set(
            name,
            lua.create_function(move |lua, queue: Option<String>| {
                runtime(lua, &c)?.driver.set_paused(
                    lua,
                    queue.as_deref().unwrap_or("default"),
                    paused,
                )
            })?,
        )?;
    }
    let c = ctx.clone();
    t.set(
        "paused",
        lua.create_function(move |lua, ()| {
            let out = lua.create_table()?;
            for (i, q) in runtime(lua, &c)?.driver.paused(lua)?.iter().enumerate() {
                out.raw_set(i + 1, q.as_str())?;
            }
            Ok(out)
        })?,
    )?;
    Ok(())
}

/// `ob queue <command>`: runs against the project's configured queue and prints the result.
pub fn command(lua: &Lua, args: &[String]) -> anyhow::Result<()> {
    let ctx = lua
        .app_data_ref::<RuntimeContext>()
        .map(|c| c.clone())
        .ok_or_else(|| anyhow::anyhow!("runtime context missing"))?;
    let rt: Arc<QueueRuntime> = runtime(lua, &ctx).map_err(|e| anyhow::anyhow!("{e}"))?;
    let map = |e: mlua::Error| anyhow::anyhow!("{e}");
    let arg = |i: usize| args.get(i).map(String::as_str);
    let queue_arg = arg(1);

    match arg(0).unwrap_or("stats") {
        "check-driver" => super::check::run(lua, rt.driver.clone())?,
        "stats" => {
            let queues: Vec<String> = match queue_arg {
                Some(q) => vec![q.to_string()],
                None => vec!["default".to_string()],
            };
            let paint = crate::style::Style::stdout();
            println!(
                "{}",
                paint.bold(format!(
                    "{:<16} {:>8} {:>8} {:>8} {:>8}  oldest",
                    "queue", "pending", "running", "done", "failed"
                ))
            );
            for q in queues {
                let st = rt.driver.stats(lua, Some(&q)).map_err(map)?;
                let failed = format!("{:>8}", st.failed);
                let failed = if st.failed > 0 {
                    paint.bold_red(failed)
                } else {
                    paint.dim(failed)
                };
                let name = paint.cyan(format!("{q:<16}"));
                println!(
                    "{name} {:>8} {:>8} {:>8} {failed}  {}s",
                    st.pending, st.running, st.done, st.oldest_age
                );
            }
            let paused = rt.driver.paused(lua).unwrap_or_default();
            if !paused.is_empty() {
                println!("{} {}", paint.yellow("paused:"), paused.join(", "));
            }
        }
        "failed" => {
            let jobs = rt.driver.failed(lua, 50).map_err(map)?;
            if jobs.is_empty() {
                println!("{}", crate::style::Style::stdout().green("no failed jobs"));
            }
            for j in jobs {
                let first_line = j
                    .last_error
                    .as_deref()
                    .and_then(|e| e.lines().next())
                    .unwrap_or("");
                let st = crate::style::Style::stdout();
                println!(
                    "{}  {} {} {}  {}",
                    st.bold(format!("{:>6}", j.id.text())),
                    st.cyan(format!("{:<10}", j.queue)),
                    format_args!("{:<24}", j.name),
                    st.yellow(format!("{}/{} tries", j.attempts, j.tries)),
                    st.red(first_line)
                );
            }
        }
        "retry" => {
            let target = arg(1).ok_or_else(|| anyhow::anyhow!("usage: ob queue retry <id|all>"))?;
            let n = if target == "all" {
                rt.driver.retry(lua, None)
            } else {
                rt.driver.retry(lua, Some(&job_id(target)))
            }
            .map_err(map)?;
            println!(
                "{}",
                crate::style::ok(format!("{n} job(s) put back in the queue"))
            );
        }
        "forget" => {
            let target = arg(1).ok_or_else(|| anyhow::anyhow!("usage: ob queue forget <id>"))?;
            let id = job_id(target);
            if rt.driver.forget(lua, &id).map_err(map)? {
                println!("{}", crate::style::ok(format!("forgot job {target}")));
            } else {
                anyhow::bail!("no failed job with id {target}");
            }
        }
        "flush" => println!(
            "{}",
            crate::style::ok(format!(
                "{} failed job(s) removed",
                rt.driver.flush(lua).map_err(map)?
            ))
        ),
        "prune" => {
            let (done, failed) = retention(&ctx);
            let now = now_ms();
            let n = rt
                .driver
                .prune(
                    lua,
                    now - (done as i64) * 1000,
                    now - (failed as i64) * 1000,
                )
                .map_err(map)?;
            println!("{}", crate::style::ok(format!("{n} job(s) removed")));
        }
        "pause" | "resume" => {
            let paused = arg(0) == Some("pause");
            let q = queue_arg.unwrap_or("default");
            rt.driver.set_paused(lua, q, paused).map_err(map)?;
            let word = if paused {
                crate::style::warn("paused")
            } else {
                crate::style::ok("resumed")
            };
            println!("queue {} {word}", crate::style::Style::stdout().cyan(q));
        }
        other => anyhow::bail!(
            "unknown queue command '{other}'. Try: stats, failed, retry, forget, flush, prune, pause, resume, check-driver"
        ),
    }
    Ok(())
}

/// A job id as typed: a number for the `database` driver, text for the others.
fn job_id(text: &str) -> JobId {
    text.parse()
        .map(JobId::Int)
        .unwrap_or_else(|_| JobId::Str(text.to_string()))
}
