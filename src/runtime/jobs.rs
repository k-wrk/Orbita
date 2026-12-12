use std::time::Duration;

use mlua::{Function, Lua, Result as LuaResult, Table, Value};

// ============================================================================
// `ob:cron` — In-process Async Scheduler
// ============================================================================

pub fn build_cron_module(lua: &Lua) -> LuaResult<Table> {
    let t = lua.create_table()?;

    // cron.every(seconds, fn, opts?) — runs `fn()` periodically on the Tokio runtime
    // opts = { max_runs = N, immediate = true }
    t.set(
        "every",
        lua.create_function(|_, (secs, func, opts): (f64, Function, Option<Table>)| {
            let interval_ms = (secs.max(0.01) * 1000.0) as u64;
            let max_runs = opts.as_ref().and_then(|o| o.get::<usize>("max_runs").ok());
            let immediate = opts
                .as_ref()
                .and_then(|o| o.get::<bool>("immediate").ok())
                .unwrap_or(false);

            tokio::spawn(async move {
                let mut runs = 0usize;
                if immediate {
                    if let Err(e) = func.call_async::<Value>(()).await {
                        eprintln!("[ob:cron] job error: {e}");
                    }
                    runs += 1;
                    if max_runs.is_some_and(|m| runs >= m) {
                        return;
                    }
                }
                let mut ticker = tokio::time::interval(Duration::from_millis(interval_ms));
                ticker.tick().await; // consume initial immediate tick
                loop {
                    ticker.tick().await;
                    if let Err(e) = func.call_async::<Value>(()).await {
                        eprintln!("[ob:cron] job error: {e}");
                    }
                    runs += 1;
                    if max_runs.is_some_and(|m| runs >= m) {
                        break;
                    }
                }
            });

            Ok(true)
        })?,
    )?;

    // cron.sleep(seconds) — async non-blocking sleep
    t.set(
        "sleep",
        lua.create_async_function(|_, secs: f64| async move {
            let ms = (secs.max(0.0) * 1000.0) as u64;
            tokio::time::sleep(Duration::from_millis(ms)).await;
            Ok(())
        })?,
    )?;

    Ok(t)
}
