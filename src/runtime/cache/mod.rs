use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant, SystemTime};

use mlua::{Function, Lua, LuaSerdeExt, Result as LuaResult, Table, Value};
use sha2::{Digest, Sha256};

use crate::runtime::stdlib::RuntimeContext;

/// A cache that waits on Redis for ever would hold every request that asks it: bound the connect and each command.
#[cfg(feature = "redis")]
const REDIS_IO: Duration = Duration::from_secs(5);
#[cfg(feature = "redis")]
const REDIS_CONNECT: Duration = Duration::from_secs(7);

mod assets;
mod store;
mod templates;
#[cfg(test)]
mod tests;

pub use assets::*;
use store::*;
pub use templates::*;

pub fn build_cache_module(
    lua: &Lua,
    ctx: &crate::runtime::stdlib::RuntimeContext,
) -> LuaResult<Table> {
    apply_configured_driver(&ctx.project_dir, &ctx.permissions)?;
    let t = lua.create_table()?;
    add_driver_functions(lua, &t, ctx.permissions.clone())?;
    add_entry_functions(lua, &t)?;
    add_admin_functions(lua, &t)?;
    Ok(t)
}

/// Puts the `[cache]` section of `config.toml` (or `CACHE_DRIVER` / `REDIS_URL`) to work, once per
/// process. Without it the driver stays `memory` until the code calls `cache.use(...)`, and sessions
/// and cached values vanish on every restart.
fn apply_configured_driver(
    project_dir: &Path,
    perms: &crate::permissions::Permissions,
) -> LuaResult<()> {
    static APPLIED: OnceLock<()> = OnceLock::new();
    if APPLIED.set(()).is_err() {
        return Ok(());
    }
    let cfg = crate::config::AppConfig::load(project_dir).cache;
    let driver = match cfg.driver.trim().to_ascii_lowercase().as_str() {
        "" | "memory" | "mem" => return Ok(()),
        "sqlite" | "solid" => {
            let path = if Path::new(&cfg.path).is_absolute() {
                cfg.path.clone()
            } else {
                project_dir.join(&cfg.path).to_string_lossy().into_owned()
            };
            if path != ":memory:" {
                let p = Path::new(&path);
                perms
                    .check_read(p)
                    .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                perms
                    .check_write(p)
                    .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            }
            ExternalCacheDriver::Sqlite(Mutex::new(open_sqlite_cache(&path)?))
        }
        #[cfg(feature = "redis")]
        "redis" | "valkey" => {
            perms
                .check_net(&cfg.url)
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            let client = redis::Client::open(cfg.url.as_str()).map_err(|e| {
                mlua::Error::RuntimeError(format!(
                    "ob:cache redis('{}'): {e}",
                    crate::config::redact_database_url(&cfg.url)
                ))
            })?;
            let conn = crate::runtime::redis_conn::open_bounded(&client, REDIS_IO, REDIS_CONNECT)
                .map_err(|e| {
                mlua::Error::RuntimeError(format!("ob:cache redis connect: {e}"))
            })?;
            ExternalCacheDriver::Redis(Mutex::new(conn))
        }
        #[cfg(not(feature = "redis"))]
        "redis" | "valkey" => {
            return Err(mlua::Error::RuntimeError(
                "ob:cache driver 'redis' requires the 'redis' feature (rebuild with --features redis)"
                    .into(),
            ));
        }
        other => {
            return Err(mlua::Error::RuntimeError(format!(
                "config.toml [cache] driver '{other}' is not known (expected 'memory', 'sqlite' or 'redis')"
            )));
        }
    };
    *active_driver()
        .write()
        .map_err(|_| mlua::Error::RuntimeError("cache driver lock poisoned".into()))? = driver;
    Ok(())
}

fn add_driver_functions(
    lua: &Lua,
    t: &Table,
    perms: std::sync::Arc<crate::permissions::Permissions>,
) -> LuaResult<()> {
    // cache.driver() -> "memory" | "sqlite" | "redis"
    t.set(
        "driver",
        lua.create_function(|_, ()| {
            let drv = active_driver()
                .read()
                .map_err(|_| mlua::Error::RuntimeError("cache driver lock poisoned".into()))?;
            Ok(drv.name())
        })?,
    )?;

    // cache.use("memory" | "sqlite" | "redis", opts?)
    t.set(
        "use",
        lua.create_function(move |_, (driver, opts): (String, Option<Table>)| {
            let new_drv = match driver.trim().to_ascii_lowercase().as_str() {
                "memory" | "mem" => ExternalCacheDriver::Memory,
                "sqlite" | "solid" => {
                    let path = opts
                        .as_ref()
                        .and_then(|o| o.get::<String>("path").ok())
                        .unwrap_or_else(|| "storage/cache.db".to_string());
                    if path != ":memory:" {
                        let p = Path::new(&path);
                        perms
                            .check_read(p)
                            .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                        perms
                            .check_write(p)
                            .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                    }
                    let conn = open_sqlite_cache(&path)?;
                    ExternalCacheDriver::Sqlite(Mutex::new(conn))
                }
                #[cfg(feature = "redis")]
                "redis" | "valkey" => {
                    let url = opts
                        .as_ref()
                        .and_then(|o| o.get::<String>("url").ok())
                        .or_else(|| std::env::var("REDIS_URL").ok())
                        .unwrap_or_else(|| "redis://127.0.0.1/".to_string());
                    perms
                        .check_net(&url)
                        .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                    let client = redis::Client::open(url.as_str()).map_err(|e| {
                        mlua::Error::RuntimeError(format!(
                            "ob:cache redis('{}'): {e}",
                            crate::config::redact_database_url(&url)
                        ))
                    })?;
                    let conn =
                        crate::runtime::redis_conn::open_bounded(&client, REDIS_IO, REDIS_CONNECT)
                            .map_err(|e| {
                                mlua::Error::RuntimeError(format!("ob:cache redis connect: {e}"))
                            })?;
                    ExternalCacheDriver::Redis(Mutex::new(conn))
                }
                #[cfg(not(feature = "redis"))]
                "redis" | "valkey" => {
                    return Err(mlua::Error::RuntimeError(
                        "ob:cache driver 'redis' requires the 'redis' feature (rebuild with --features redis)"
                            .into(),
                    ));
                }
                other => {
                    return Err(mlua::Error::RuntimeError(format!(
                        "ob:cache unknown driver '{other}' (expected 'memory', 'sqlite', or 'redis')"
                    )));
                }
            };
            let mut drv = active_driver()
                .write()
                .map_err(|_| mlua::Error::RuntimeError("cache driver lock poisoned".into()))?;
            *drv = new_drv;
            Ok(true)
        })?,
    )?;
    Ok(())
}

fn add_entry_functions(lua: &Lua, t: &Table) -> LuaResult<()> {
    // cache.get(key) -> value | nil
    t.set(
        "get",
        lua.create_function(|lua, key: String| match cache_get_value(&key)? {
            Some(v) => lua.to_value(&v),
            None => Ok(Value::Nil),
        })?,
    )?;

    // cache.set(key, value, ttl_seconds?) -> true
    t.set(
        "set",
        lua.create_function(|lua, (key, value, ttl): (String, Value, Option<f64>)| {
            if matches!(value, Value::Nil) {
                cache_delete_key(&key)?;
                return Ok(true);
            }
            let json_val: serde_json::Value = lua.from_value(value)?;
            cache_set_value(key, json_val, ttl)?;
            Ok(true)
        })?,
    )?;

    // cache.has(key) -> boolean
    t.set(
        "has",
        lua.create_function(|_, key: String| Ok(cache_get_value(&key)?.is_some()))?,
    )?;

    // cache.delete(key) -> boolean
    t.set(
        "delete",
        lua.create_function(|_, key: String| cache_delete_key(&key))?,
    )?;

    // cache.delete_prefix(prefix) -> integer (count deleted)
    t.set(
        "delete_prefix",
        lua.create_function(|_, prefix: String| cache_delete_prefix_keys(&prefix))?,
    )?;

    // cache.clear() -> nil
    t.set("clear", lua.create_function(|_, ()| cache_clear_all())?)?;

    // cache.remember(key, ttl_seconds, fn) -> value
    t.set(
        "remember",
        lua.create_function(
            |lua, (key, ttl, compute): (String, Option<f64>, Function)| {
                if let Some(v) = cache_get_value(&key)? {
                    return lua.to_value(&v);
                }

                let fresh: Value = compute.call(())?;
                if !matches!(fresh, Value::Nil) {
                    let json_val: serde_json::Value = lua.from_value(fresh.clone())?;
                    cache_set_value(key, json_val, ttl)?;
                }
                Ok(fresh)
            },
        )?,
    )?;
    Ok(())
}

fn add_admin_functions(lua: &Lua, t: &Table) -> LuaResult<()> {
    // cache.configure({ max_entries = 10000 })
    t.set(
        "configure",
        lua.create_function(|_, opts: Table| {
            let mut store = app_cache()
                .write()
                .map_err(|_| mlua::Error::RuntimeError("cache lock poisoned".into()))?;
            if let Ok(max) = opts.get::<usize>("max_entries") {
                store.max_entries = max.max(1);
                while store.entries.len() > store.max_entries {
                    if let Some(oldest_key) = store
                        .entries
                        .iter()
                        .min_by_key(|(_, e)| e.last_accessed)
                        .map(|(k, _)| k.clone())
                    {
                        store.entries.remove(&oldest_key);
                    } else {
                        break;
                    }
                }
            }
            Ok(())
        })?,
    )?;

    // cache.stats() -> { size, max_entries, hits, misses, templates_cached, assets_cached }
    t.set(
        "stats",
        lua.create_function(|lua, ()| {
            let (size, max_entries, hits, misses) = {
                let mut store = app_cache()
                    .write()
                    .map_err(|_| mlua::Error::RuntimeError("cache lock poisoned".into()))?;
                store.purge_expired(Instant::now());
                (
                    store.entries.len(),
                    store.max_entries,
                    store.hits.load(Ordering::Relaxed),
                    store.misses.load(Ordering::Relaxed),
                )
            };
            let stats = lua.create_table()?;
            stats.set("size", size)?;
            stats.set("max_entries", max_entries)?;
            stats.set("hits", hits)?;
            stats.set("misses", misses)?;
            stats.set("templates_cached", template_cache_len())?;
            stats.set("assets_cached", asset_cache_len())?;
            Ok(stats)
        })?,
    )?;
    Ok(())
}

/// Readiness check for `/_orbita/ready`: the active driver, and for Redis / SQLite a live round trip.
pub fn health_check() -> Result<&'static str, String> {
    use store::*;
    let drv = active_driver()
        .read()
        .map_err(|_| "cache driver lock poisoned".to_string())?;
    match &*drv {
        ExternalCacheDriver::Memory => Ok("memory"),
        ExternalCacheDriver::Sqlite(conn) => {
            let c = conn.lock().map_err(|_| "cache lock poisoned".to_string())?;
            c.query_row("SELECT 1", [], |_| Ok(()))
                .map_err(|e| format!("cache sqlite: {e}"))?;
            Ok("sqlite")
        }
        #[cfg(feature = "redis")]
        ExternalCacheDriver::Redis(conn) => {
            let mut c = conn.lock().map_err(|_| "cache lock poisoned".to_string())?;
            redis::cmd("PING")
                .query::<String>(&mut *c)
                .map_err(|e| format!("cache redis: {e}"))?;
            Ok("redis")
        }
    }
}
