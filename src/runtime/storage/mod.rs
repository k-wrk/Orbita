use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use mlua::{Lua, Result as LuaResult, Table, UserData, UserDataMethods, Value};
use sha2::{Digest, Sha256};

use crate::runtime::context::{hmac_sha256, parse_duration_secs};
use crate::runtime::stdlib::RuntimeContext;

mod config;
mod disk;
mod local;
mod s3;
#[cfg(test)]
mod tests;

use config::*;
use disk::*;
use local::*;
pub use s3::*;
#[cfg(feature = "sqs")]
pub(crate) use s3::{sha256_hex, utc_amz_timestamps};

pub fn build_storage_module(lua: &Lua, ctx: RuntimeContext) -> LuaResult<Table> {
    let (def_name, initial_disks) = load_default_disks(&ctx);
    let default_disk = Arc::new(RwLock::new(def_name));
    let disks = Arc::new(RwLock::new(initial_disks));
    let http = reqwest::Client::new();

    let t = lua.create_table()?;

    // storage.configure(tbl)
    {
        let default_disk = default_disk.clone();
        let disks = disks.clone();
        let project_dir = ctx.project_dir.clone();
        t.set(
            "configure",
            lua.create_function(move |_, cfg: Table| {
                if let Ok(def) = cfg.get::<String>("default") {
                    *default_disk.write().unwrap() = def;
                }
                if let Ok(dmap) = cfg.get::<Table>("disks") {
                    let mut guard = disks.write().unwrap();
                    for pair in dmap.pairs::<String, Table>() {
                        let (name, dt) = pair?;
                        let driver = dt
                            .get::<String>("driver")
                            .unwrap_or_else(|_| "local".into());
                        let conf = match driver.as_str() {
                            "s3" => DiskConfig::S3 {
                                bucket: dt.get::<String>("bucket").unwrap_or_default(),
                                region: dt
                                    .get::<String>("region")
                                    .unwrap_or_else(|_| "us-east-1".into()),
                                endpoint: dt.get::<String>("endpoint").ok(),
                                access_key: dt.get::<String>("access_key").unwrap_or_default(),
                                secret_key: dt.get::<String>("secret_key").unwrap_or_default(),
                                force_path_style: dt
                                    .get::<bool>("force_path_style")
                                    .unwrap_or(false),
                            },
                            "memory" => DiskConfig::Memory,
                            _ => {
                                let root = dt
                                    .get::<String>("root")
                                    .map(|r| {
                                        let p = PathBuf::from(&r);
                                        if p.is_absolute() {
                                            p
                                        } else {
                                            project_dir.join(p)
                                        }
                                    })
                                    .unwrap_or_else(|_| project_dir.join("storage/uploads"));
                                DiskConfig::Local { root }
                            }
                        };
                        guard.insert(name, conf);
                    }
                }
                Ok(true)
            })?,
        )?;
    }

    // storage.disk(name?) -> StorageDisk
    {
        let default_disk = default_disk.clone();
        let disks = disks.clone();
        let ctx_c = ctx.clone();
        let http_c = http.clone();
        t.set(
            "disk",
            lua.create_function(move |lua, name: Option<String>| {
                let target = name.unwrap_or_else(|| default_disk.read().unwrap().clone());
                let conf = disks.read().unwrap().get(&target).cloned().ok_or_else(|| {
                    mlua::Error::RuntimeError(format!("ob:storage unknown disk '{target}'"))
                })?;
                lua.create_userdata(StorageDisk {
                    name: target,
                    config: conf,
                    ctx: ctx_c.clone(),
                    http: http_c.clone(),
                })
            })?,
        )?;
    }

    // storage.fake() / storage.restore()
    t.set(
        "fake",
        lua.create_function(|_, ()| {
            let mut g = fake_storage_store().lock().unwrap();
            *g = Some(HashMap::new());
            Ok(true)
        })?,
    )?;

    t.set(
        "restore",
        lua.create_function(|_, ()| {
            let mut g = fake_storage_store().lock().unwrap();
            *g = None;
            Ok(true)
        })?,
    )?;

    // storage.inline(bytes) -> response | nil, reason
    // Serves an image in the page: only raster types, a private cache and no content sniffing.
    // SVG is refused because it can carry script.
    t.set(
        "inline",
        lua.create_function(|lua, bytes: Option<mlua::String>| {
            let Some(bytes) = bytes else {
                return Ok((Value::Nil, Some("no such file".to_string())));
            };
            let data = bytes.as_bytes();
            let mime = crate::runtime::upload::sniff(&data);
            if !crate::runtime::upload::is_raster(mime) {
                return Ok((Value::Nil, Some(format!("{mime} is not served inline"))));
            }
            let resp = lua.create_table()?;
            resp.set("__orb_response", true)?;
            resp.set("status", 200)?;
            let h = lua.create_table()?;
            h.set("Content-Type", mime)?;
            h.set("X-Content-Type-Options", "nosniff")?;
            h.set("Cache-Control", "private, max-age=3600")?;
            h.set("Content-Disposition", "inline")?;
            resp.set("headers", h)?;
            resp.set("body", lua.create_string(&*data)?)?;
            Ok((Value::Table(resp), None))
        })?,
    )?;

    Ok(t)
}

#[cfg(test)]
pub(crate) fn s3_presigned_url_for_tests(endpoint: Option<&str>) -> LuaResult<String> {
    s3_host_and_url("bucket", "us-east-1", endpoint, true, "key.txt").map(|(_, _, url)| url)
}

#[cfg(test)]
pub(crate) fn sanitize_key_for_tests(key: &str) -> LuaResult<String> {
    sanitize_s3_key(key)
}
