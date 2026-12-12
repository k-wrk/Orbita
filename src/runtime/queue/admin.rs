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
        "import-legacy" => println!(
            "moved {} job(s) from the 0.9.5 _orbita_jobs table",
            import_legacy(lua, &ctx, &rt)?
        ),
        "check-driver" => super::check::run(lua, rt.driver.clone())?,
        "stats" => {
            let queues: Vec<String> = match queue_arg {
                Some(q) => vec![q.to_string()],
                None => vec!["default".to_string()],
            };
            println!(
                "{:<16} {:>8} {:>8} {:>8} {:>8}  oldest",
                "queue", "pending", "running", "done", "failed"
            );
            for q in queues {
                let st = rt.driver.stats(lua, Some(&q)).map_err(map)?;
                println!(
                    "{:<16} {:>8} {:>8} {:>8} {:>8}  {}s",
                    q, st.pending, st.running, st.done, st.failed, st.oldest_age
                );
            }
            let paused = rt.driver.paused(lua).unwrap_or_default();
            if !paused.is_empty() {
                println!("paused: {}", paused.join(", "));
            }
        }
        "failed" => {
            let jobs = rt.driver.failed(lua, 50).map_err(map)?;
            if jobs.is_empty() {
                println!("no failed jobs");
            }
            for j in jobs {
                let first_line = j
                    .last_error
                    .as_deref()
                    .and_then(|e| e.lines().next())
                    .unwrap_or("");
                println!(
                    "{:>6}  {:<10} {:<24} {}/{} tries  {}",
                    j.id.text(),
                    j.queue,
                    j.name,
                    j.attempts,
                    j.tries,
                    first_line
                );
            }
        }
        "retry" => {
            let target = arg(1).ok_or_else(|| anyhow::anyhow!("usage: ob queue retry <id|all>"))?;
            let n = if target == "all" {
                rt.driver.retry(lua, None)
            } else {
                let id = JobId::Int(
                    target
                        .parse()
                        .map_err(|_| anyhow::anyhow!("not a job id: {target}"))?,
                );
                rt.driver.retry(lua, Some(&id))
            }
            .map_err(map)?;
            println!("{n} job(s) put back in the queue");
        }
        "forget" => {
            let target = arg(1).ok_or_else(|| anyhow::anyhow!("usage: ob queue forget <id>"))?;
            let id = JobId::Int(
                target
                    .parse()
                    .map_err(|_| anyhow::anyhow!("not a job id: {target}"))?,
            );
            if rt.driver.forget(lua, &id).map_err(map)? {
                println!("forgot job {target}");
            } else {
                anyhow::bail!("no failed job with id {target}");
            }
        }
        "flush" => println!(
            "{} failed job(s) removed",
            rt.driver.flush(lua).map_err(map)?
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
            println!("{n} job(s) removed");
        }
        "pause" | "resume" => {
            let paused = arg(0) == Some("pause");
            let q = queue_arg.unwrap_or("default");
            rt.driver.set_paused(lua, q, paused).map_err(map)?;
            println!("queue {q} {}", if paused { "paused" } else { "resumed" });
        }
        other => anyhow::bail!(
            "unknown queue command '{other}'. Try: stats, failed, retry, forget, flush, prune, pause, resume, check-driver, import-legacy"
        ),
    }
    Ok(())
}

/// `ob queue import-legacy`: moves the waiting jobs of the 0.9.5 `_orbita_jobs` table (SQLite) into
/// the configured queue and marks the old rows `imported`. Run it once after upgrading.
pub(super) fn import_legacy(
    lua: &Lua,
    ctx: &RuntimeContext,
    rt: &QueueRuntime,
) -> anyhow::Result<usize> {
    use rusqlite::types::Value as SqlValue;
    let map = |e: mlua::Error| anyhow::anyhow!("{e}");
    let access = crate::runtime::db::default_access(lua, ctx).map_err(map)?;
    let rows = match access.query(
        lua,
        "SELECT id, queue, job_type, payload, attempts, max_retries, run_at FROM _orbita_jobs \
         WHERE status IN ('pending', 'running') ORDER BY id",
        &[],
    ) {
        Ok(rows) => rows,
        Err(_) => return Ok(0), // no legacy table: nothing to move
    };
    let mut moved = 0;
    for row in rows.sequence_values::<Table>() {
        let row = row.map_err(map)?;
        let text = |k: &str| row.get::<String>(k).unwrap_or_default();
        let num = |k: &str| row.get::<i64>(k).unwrap_or(0);
        let opts = super::JobOptions {
            queue: Some(text("queue")),
            tries: Some((num("max_retries").max(0) as u32) + 1),
            ..Default::default()
        };
        let mut job = rt
            .build_job(&text("job_type"), text("payload"), &opts)
            .map_err(map)?;
        job.available_at = num("run_at") * 1000; // the 0.9.5 table counted seconds
        job.attempts = u32::try_from(num("attempts")).unwrap_or(0);
        rt.driver.push(lua, &job).map_err(map)?;
        access
            .exec(
                "UPDATE _orbita_jobs SET status = 'imported' WHERE id = ?",
                &[SqlValue::Integer(num("id"))],
            )
            .map_err(map)?;
        moved += 1;
    }
    Ok(moved)
}
