use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use argon2::{
    Argon2,
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
};
use bytes::Bytes;
use flate2::{Compression, write::GzEncoder};
use futures_util::{SinkExt, StreamExt};
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Incoming;
use hyper::header::{HeaderName, HeaderValue};
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as AutoServerBuilder;
use hyper_util::server::graceful::GracefulShutdown;
use mlua::{
    Function, Lua, LuaSerdeExt, MultiValue, Result as LuaResult, Table, UserData, UserDataMethods,
    Value,
};
use rusqlite::{Connection, types::Value as SqlValue};
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;

use crate::permissions::Permissions;

/// Contexto compartilhado pelos módulos nativos `orb:*`.
#[derive(Clone)]
pub struct RuntimeContext {
    pub project_dir: PathBuf,
    pub permissions: Arc<Permissions>,
    pub embedded_files: Option<Arc<HashMap<String, Vec<u8>>>>,
    pub script_args: Arc<Vec<String>>,
}

/// Constrói um módulo nativo `ob:<nome>` sob demanda.
pub fn load_builtin_module(
    lua: &Lua,
    name: &str,
    ctx: &RuntimeContext,
) -> LuaResult<Option<Table>> {
    let module = match name {
        "ob:fs" => build_fs_module(lua, ctx.clone())?,
        "ob:json" => build_json_module(lua)?,
        "ob:env" => build_env_module(lua, ctx.clone())?,
        "ob:http" => build_http_module(lua, ctx.clone())?,
        "ob:router" => crate::runtime::router::build_router_module(lua, ctx.clone())?,
        "ob:sqlite" => build_sqlite_module(lua, ctx.clone())?,
        "ob:db" => crate::runtime::db::build_db_module(lua, ctx.clone())?,
        "ob:mongo" => crate::runtime::mongo::build_mongo_module(lua, ctx.clone())?,
        "ob:embed" => build_embed_module(lua, ctx.clone())?,
        "ob:html" => build_html_module(lua, ctx.clone())?,
        "ob:crypto" => build_crypto_module(lua)?,
        "ob:path" => build_path_module(lua)?,
        "ob:process" => build_process_module(lua, ctx.clone())?,
        "ob:config" => build_config_module(lua, ctx.clone())?,
        "ob:cache" => crate::runtime::cache::build_cache_module(lua)?,
        "ob:log" => crate::runtime::observability::build_log_module(lua, ctx.project_dir.clone())?,
        "ob:queue" => crate::runtime::jobs::build_queue_module(lua, ctx.clone())?,
        "ob:cron" => crate::runtime::jobs::build_cron_module(lua)?,
        "ob:context" => crate::runtime::context::build_context_module(lua)?,
        "ob:feature" => crate::runtime::feature::build_feature_module(lua, ctx.clone())?,
        "ob:workflow" => crate::runtime::workflow::build_workflow_module(lua, ctx.clone())?,
        "ob:storage" => crate::runtime::storage::build_storage_module(lua, ctx.clone())?,
        "ob:mail" => crate::runtime::mail::build_mail_module(lua, ctx.clone())?,
        "ob:broadcast" => crate::runtime::broadcast::build_broadcast_module(lua)?,
        "ob:auth" => crate::runtime::auth::build_auth_module(lua)?,
        "ob:i18n" => crate::runtime::i18n::build_i18n_module(lua, ctx.clone())?,
        "ob:cli" => crate::runtime::cli_mod::build_cli_module(lua, ctx.clone())?,
        _ => return Ok(None),
    };
    Ok(Some(module))
}

// ============================================================================
// orb:fs
// ============================================================================

fn build_fs_module(lua: &Lua, ctx: RuntimeContext) -> LuaResult<Table> {
    let t = lua.create_table()?;

    let perms = ctx.permissions.clone();
    t.set(
        "read_file",
        lua.create_function(move |_, path: String| {
            let p = Path::new(&path);
            perms
                .check_read(p)
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            std::fs::read_to_string(p)
                .map_err(|e| mlua::Error::RuntimeError(format!("fs.read_file('{path}'): {e}")))
        })?,
    )?;

    let perms = ctx.permissions.clone();
    t.set(
        "write_file",
        lua.create_function(move |_, (path, content): (String, String)| {
            let p = Path::new(&path);
            perms
                .check_write(p)
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            if let Some(parent) = p.parent()
                && !parent.as_os_str().is_empty()
            {
                let _ = std::fs::create_dir_all(parent);
            }
            std::fs::write(p, content)
                .map_err(|e| mlua::Error::RuntimeError(format!("fs.write_file('{path}'): {e}")))
        })?,
    )?;

    let perms = ctx.permissions.clone();
    t.set(
        "exists",
        lua.create_function(move |_, path: String| {
            let p = Path::new(&path);
            perms
                .check_read(p)
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            Ok(p.exists())
        })?,
    )?;

    let perms = ctx.permissions.clone();
    t.set(
        "read_dir",
        lua.create_function(move |lua, path: String| {
            let p = Path::new(&path);
            perms
                .check_read(p)
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            let entries = std::fs::read_dir(p)
                .map_err(|e| mlua::Error::RuntimeError(format!("fs.read_dir('{path}'): {e}")))?;
            let list = lua.create_table()?;
            let mut idx = 1usize;
            for entry in entries.flatten() {
                list.set(idx, entry.file_name().to_string_lossy().to_string())?;
                idx += 1;
            }
            Ok(list)
        })?,
    )?;

    let perms = ctx.permissions.clone();
    t.set(
        "mkdir",
        lua.create_function(move |_, path: String| {
            let p = Path::new(&path);
            perms
                .check_write(p)
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            std::fs::create_dir_all(p)
                .map_err(|e| mlua::Error::RuntimeError(format!("fs.mkdir('{path}'): {e}")))
        })?,
    )?;

    let perms = ctx.permissions.clone();
    t.set(
        "remove",
        lua.create_function(move |_, path: String| {
            let p = Path::new(&path);
            perms
                .check_write(p)
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            if p.is_dir() {
                std::fs::remove_dir_all(p)
            } else {
                std::fs::remove_file(p)
            }
            .map_err(|e| mlua::Error::RuntimeError(format!("fs.remove('{path}'): {e}")))
        })?,
    )?;

    let perms = ctx.permissions.clone();
    t.set(
        "stat",
        lua.create_function(move |lua, path: String| {
            let p = Path::new(&path);
            perms
                .check_read(p)
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            let meta = std::fs::metadata(p)
                .map_err(|e| mlua::Error::RuntimeError(format!("fs.stat('{path}'): {e}")))?;
            let info = lua.create_table()?;
            info.set("size", meta.len())?;
            info.set("is_file", meta.is_file())?;
            info.set("is_dir", meta.is_dir())?;
            Ok(info)
        })?,
    )?;

    Ok(t)
}

// ============================================================================
// orb:json
// ============================================================================

fn build_json_module(lua: &Lua) -> LuaResult<Table> {
    let t = lua.create_table()?;

    t.set(
        "encode",
        lua.create_function(|_, val: Value| {
            serde_json::to_string(&val)
                .map_err(|e| mlua::Error::RuntimeError(format!("json.encode: {e}")))
        })?,
    )?;

    t.set(
        "encode_pretty",
        lua.create_function(|_, val: Value| {
            serde_json::to_string_pretty(&val)
                .map_err(|e| mlua::Error::RuntimeError(format!("json.encode_pretty: {e}")))
        })?,
    )?;

    t.set(
        "decode",
        lua.create_function(|lua, raw: mlua::String| {
            let json_val: serde_json::Value = serde_json::from_slice(&raw.as_bytes())
                .map_err(|e| mlua::Error::RuntimeError(format!("json.decode: {e}")))?;
            lua.to_value(&json_val)
        })?,
    )?;

    Ok(t)
}

// ============================================================================
// orb:env
// ============================================================================

fn build_env_module(lua: &Lua, ctx: RuntimeContext) -> LuaResult<Table> {
    let t = lua.create_table()?;

    let perms = ctx.permissions.clone();
    let proj_env = ctx.project_dir.clone();
    t.set(
        "get",
        lua.create_function(move |_, key: String| {
            perms
                .check_env(&key)
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            let dotenv = crate::config::load_dotenv_map(&proj_env);
            Ok(crate::config::lookup_env(&key, &dotenv))
        })?,
    )?;

    let perms = ctx.permissions.clone();
    let proj_env_all = ctx.project_dir.clone();
    t.set(
        "all",
        lua.create_function(move |lua, ()| {
            perms
                .check_env("*")
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            let map = lua.create_table()?;
            // `.env` first, then real OS env vars on top (OS always wins)
            for (k, v) in crate::config::load_dotenv_map(&proj_env_all) {
                map.set(k, v)?;
            }
            for (k, v) in std::env::vars() {
                map.set(k, v)?;
            }
            Ok(map)
        })?,
    )?;

    let perms = ctx.permissions.clone();
    t.set(
        "cwd",
        lua.create_function(move |_, ()| {
            let cwd = std::env::current_dir()
                .map_err(|e| mlua::Error::RuntimeError(format!("env.cwd: {e}")))?;
            perms
                .check_read(&cwd)
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            Ok(cwd.to_string_lossy().to_string())
        })?,
    )?;

    Ok(t)
}

// ============================================================================
// orb:http (fetch + serve)
// ============================================================================

fn shared_http_client() -> Result<&'static reqwest::Client, mlua::Error> {
    static CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    let res = CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .user_agent(concat!("ob/", env!("CARGO_PKG_VERSION")))
            .tcp_nodelay(true)
            .pool_max_idle_per_host(64)
            .pool_idle_timeout(Duration::from_secs(60))
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(60))
            .redirect(fetch_redirect_policy())
            .build()
            .map_err(|e| format!("http.fetch: {e}"))
    });
    res.as_ref()
        .map_err(|e| mlua::Error::RuntimeError(e.clone()))
}

/// Hostnames that always point at the machine itself or at cloud metadata.
const SSRF_BLOCKED_HOSTS: &[&str] = &[
    "localhost",
    "localhost.localdomain",
    "ip6-localhost",
    "metadata",
    "metadata.google.internal",
    "metadata.goog",
    "instance-data",
];

/// Whether an IP address must not be reached by `http.fetch`.
///
/// Blocking loopback, private, link-local and multicast addresses is what
/// stops a request built from user input from reaching the machine itself,
/// the local network or the cloud metadata service.
fn is_blocked_fetch_ip(ip: &std::net::IpAddr) -> bool {
    // `IpAddr::is_private` and `is_broadcast` are still unstable, so the
    // ranges are checked explicitly.
    match ip {
        std::net::IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_unspecified()
                || v4.is_multicast()
                // 10.0.0.0/8
                || v4.octets()[0] == 10
                // 172.16.0.0/12
                || (v4.octets()[0] == 172 && (16..=31).contains(&v4.octets()[1]))
                // 192.168.0.0/16
                || (v4.octets()[0] == 192 && v4.octets()[1] == 168)
                // 169.254.0.0/16 (includes the cloud metadata address)
                || (v4.octets()[0] == 169 && v4.octets()[1] == 254)
                // 100.64.0.0/10 (carrier-grade NAT)
                || (v4.octets()[0] == 100 && (64..=127).contains(&v4.octets()[1]))
                // 0.0.0.0/8
                || v4.octets()[0] == 0
                // 127.0.0.0/8
                || v4.octets()[0] == 127
                // 224.0.0.0/4 and 240.0.0.0/4
                || v4.octets()[0] >= 224
        }
        std::net::IpAddr::V6(v6) => {
            let seg = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                // fc00::/7 — unique local
                || (seg[0] & 0xfe00) == 0xfc00
                // fe80::/10 — link local
                || (seg[0] & 0xffc0) == 0xfe80
                // ::ffff:0:0/96 — IPv4-mapped, checked through the v4 rules
                || (seg[0] == 0 && seg[1] == 0 && seg[2] == 0 && seg[3] == 0 && seg[4] == 0 && seg[5] == 0xffff)
        }
    }
}

/// Validates the destination of an outgoing request.
///
/// The host is resolved and **every** address it maps to is checked, so a
/// name that resolves to an internal address is rejected. This runs before
/// the request, and the redirect policy re-applies it to each hop.
async fn check_fetch_destination(url: &str) -> Result<(), mlua::Error> {
    let parsed = reqwest::Url::parse(url)
        .map_err(|e| mlua::Error::RuntimeError(format!("http.fetch: invalid URL '{url}': {e}")))?;

    match parsed.scheme() {
        "http" | "https" => {}
        other => {
            return Err(mlua::Error::RuntimeError(format!(
                "http.fetch: the '{other}' scheme is not allowed"
            )));
        }
    }

    let Some(host) = parsed.host_str() else {
        return Err(mlua::Error::RuntimeError(format!(
            "http.fetch: '{url}' has no host"
        )));
    };

    let host = host.trim_start_matches('[').trim_end_matches(']');
    let lowered = host.to_ascii_lowercase();

    if SSRF_BLOCKED_HOSTS.contains(&lowered.as_str()) {
        return Err(mlua::Error::RuntimeError(format!(
            "http.fetch: the destination '{host}' is not allowed"
        )));
    }

    // A literal address is checked directly.
    if let Ok(ip) = lowered.parse::<std::net::IpAddr>() {
        if is_blocked_fetch_ip(&ip) {
            return Err(mlua::Error::RuntimeError(format!(
                "http.fetch: the destination '{host}' is not allowed"
            )));
        }
        return Ok(());
    }

    // Otherwise resolve the name and check every address it maps to.
    let addrs = tokio::net::lookup_host((host, parsed.port_or_known_default().unwrap_or(443)))
        .await
        .map_err(|e| {
            mlua::Error::RuntimeError(format!("http.fetch: could not resolve '{host}': {e}"))
        })?;

    let mut checked = 0usize;
    for addr in addrs {
        checked += 1;
        if is_blocked_fetch_ip(&addr.ip()) {
            return Err(mlua::Error::RuntimeError(format!(
                "http.fetch: the destination '{host}' resolves to an address that is not allowed"
            )));
        }
    }
    if checked == 0 {
        return Err(mlua::Error::RuntimeError(format!(
            "http.fetch: '{host}' did not resolve to any address"
        )));
    }
    Ok(())
}

/// A redirect policy that refuses to follow a redirect to a blocked host.
///
/// The client follows redirects by default, so a permitted URL could redirect
/// to `http://169.254.169.254/` and reach the metadata service.
fn fetch_redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        let url = attempt.url();
        let host = url.host_str().unwrap_or("").to_ascii_lowercase();
        let host = host.trim_start_matches('[').trim_end_matches(']');

        let blocked_host = SSRF_BLOCKED_HOSTS.contains(&host)
            || host
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| is_blocked_fetch_ip(&ip));

        if blocked_host {
            attempt.error("http.fetch: the redirect target is not allowed")
        } else {
            attempt.follow()
        }
    })
}

/// Default number of simultaneous connections the embedded server accepts.
const DEFAULT_MAX_CONNECTIONS: usize = 512;

/// How long the server waits for a request body.
const BODY_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// How long a request handler may run before the request is abandoned.
const HANDLER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

fn build_http_module(lua: &Lua, ctx: RuntimeContext) -> LuaResult<Table> {
    let t = lua.create_table()?;

    // http.fetch(url, opts?)
    let perms = ctx.permissions.clone();
    t.set(
        "fetch",
        lua.create_async_function(move |lua, (url, opts): (String, Option<Table>)| {
            let perms = perms.clone();
            async move {
                perms
                    .check_net(&url)
                    .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;

                // The network permission is a host allowlist; it says nothing
                // about *where* that host points. Resolve it and refuse the
                // machine itself, the local network and the cloud metadata
                // service.
                check_fetch_destination(&url).await?;

                let client = shared_http_client()?;

                let method_str = opts
                    .as_ref()
                    .and_then(|o| o.get::<String>("method").ok())
                    .unwrap_or_else(|| "GET".to_string())
                    .to_uppercase();

                let method = reqwest::Method::from_bytes(method_str.as_bytes())
                    .map_err(|e| mlua::Error::RuntimeError(format!("invalid HTTP method: {e}")))?;

                let mut req = client.request(method, &url);

                if let Some(ref o) = opts {
                    if let Ok(headers) = o.get::<Table>("headers") {
                        for pair in headers.pairs::<String, String>() {
                            let (k, v) = pair?;
                            req = req.header(&k, &v);
                        }
                    }
                    if let Ok(body) = o.get::<String>("body") {
                        req = req.body(body);
                    }
                }

                let resp = req
                    .send()
                    .await
                    .map_err(|e| mlua::Error::RuntimeError(format!("http.fetch('{url}'): {e}")))?;

                let status = resp.status().as_u16();
                let ok = resp.status().is_success();
                let resp_headers = lua.create_table()?;
                for (k, v) in resp.headers() {
                    if let Ok(vs) = v.to_str() {
                        resp_headers.set(k.as_str(), vs)?;
                    }
                }
                // L-01: bounded read — a hostile server must not exhaust memory.
                const FETCH_MAX_BODY: usize = 10 * 1024 * 1024;
                if resp
                    .content_length()
                    .is_some_and(|l| l as usize > FETCH_MAX_BODY)
                {
                    return Err(mlua::Error::RuntimeError(format!(
                        "http.fetch('{url}'): response exceeds {FETCH_MAX_BODY} bytes"
                    )));
                }
                let mut resp = resp;
                let mut buf: Vec<u8> = Vec::new();
                while let Some(chunk) = resp
                    .chunk()
                    .await
                    .map_err(|e| mlua::Error::RuntimeError(format!("http.fetch body: {e}")))?
                {
                    if buf.len() + chunk.len() > FETCH_MAX_BODY {
                        return Err(mlua::Error::RuntimeError(format!(
                            "http.fetch('{url}'): response exceeds {FETCH_MAX_BODY} bytes"
                        )));
                    }
                    buf.extend_from_slice(&chunk);
                }
                let body_text = String::from_utf8_lossy(&buf).into_owned();

                let out = lua.create_table()?;
                out.set("status", status)?;
                out.set("ok", ok)?;
                out.set("headers", resp_headers)?;
                out.set("body", body_text.clone())?;
                out.set(
                    "json",
                    lua.create_function(move |lua, ()| {
                        let v: serde_json::Value = serde_json::from_str(&body_text)
                            .map_err(|e| mlua::Error::RuntimeError(format!("resp.json: {e}")))?;
                        lua.to_value(&v)
                    })?,
                )?;

                Ok(out)
            }
        })?,
    )?;

    // http.serve(handler) ou http.serve(opts, handler)
    let perms = ctx.permissions.clone();
    let project_dir = ctx.project_dir.clone();
    t.set(
        "serve",
        lua.create_async_function(move |lua, (first, second): (Value, Option<Function>)| {
            let perms = perms.clone();
            let project_dir = project_dir.clone();
            async move {
                let app_cfg = crate::config::AppConfig::load(&project_dir);
                let (opts, handler) = match (first, second) {
                    (Value::Function(h), None) => (Value::Nil, h),
                    (o, Some(h)) => (o, h),
                    _ => {
                        return Err(mlua::Error::RuntimeError(
                            "http.serve expects (handler) or (opts, handler)".into(),
                        ));
                    }
                };

                let default_compress = std::env::var("ORBITA_COMPRESS")
                    .map(|v| v != "0" && !v.eq_ignore_ascii_case("false"))
                    .unwrap_or(true);
                let default_workers = std::env::var("ORBITA_WORKERS")
                    .ok()
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(1)
                    .max(1);
                let (host, port, max_requests, max_body_size, compress, compress_min_bytes, workers, ws_handler) =
                    match opts {
                        Value::Integer(p) => (
                            app_cfg.server.host,
                            p as u16,
                            None,
                            10 * 1024 * 1024,
                            default_compress,
                            1024usize,
                            default_workers,
                            None,
                        ),
                        Value::Number(p) => (
                            app_cfg.server.host,
                            p as u16,
                            None,
                            10 * 1024 * 1024,
                            default_compress,
                            1024usize,
                            default_workers,
                            None,
                        ),
                        Value::Table(tbl) => {
                            let h = tbl
                                .get::<String>("host")
                                .unwrap_or_else(|_| app_cfg.server.host.clone());
                            let p = tbl.get::<u16>("port").unwrap_or(app_cfg.server.port);
                            let max = tbl.get::<usize>("max_requests").ok();
                            let max_body = tbl
                                .get::<usize>("max_body_size")
                                .unwrap_or(10 * 1024 * 1024);
                            let comp = tbl.get::<bool>("compress").unwrap_or(default_compress);
                            let comp_min = tbl.get::<usize>("compress_min_bytes").unwrap_or(1024);
                            let w = tbl.get::<usize>("workers").unwrap_or(default_workers).max(1);
                            let ws = tbl.get::<Function>("ws").ok();
                            (h, p, max, max_body, comp, comp_min, w, ws)
                        }
                        _ => (
                            app_cfg.server.host,
                            app_cfg.server.port,
                            None,
                            10 * 1024 * 1024,
                            default_compress,
                            1024usize,
                            default_workers,
                            None,
                        ),
                    };

                let bind_addr = format!("{host}:{port}");
                perms
                    .check_net(&bind_addr)
                    .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;

                // Multi-core SO_REUSEPORT cluster mode when `workers > 1` and not already a worker
                if workers > 1 && std::env::var("ORBITA_WORKER_ID").is_err() {
                    let exe = std::env::current_exe().map_err(|e| {
                        mlua::Error::RuntimeError(format!("http.serve workers current_exe: {e}"))
                    })?;
                    let raw_args: Vec<String> = std::env::args().skip(1).collect();
                    println!(
                        "Orbita HTTP cluster starting {workers} SO_REUSEPORT workers on http://{bind_addr}"
                    );
                    let mut children = Vec::with_capacity(workers);
                    for id in 1..=workers {
                        let child = tokio::process::Command::new(&exe)
                            .args(&raw_args)
                            .env("ORBITA_WORKER_ID", id.to_string())
                            .spawn()
                            .map_err(|e| {
                                mlua::Error::RuntimeError(format!("spawn worker {id}: {e}"))
                            })?;
                        children.push(child);
                    }
                    let _ = tokio::signal::ctrl_c().await;
                    println!("\nShutting down {workers} Orbita workers...");
                    for mut child in children {
                        let _ = child.kill().await;
                    }
                    return Ok(());
                }

                let listener = bind_reuseport_listener(&bind_addr).await.map_err(|e| {
                    mlua::Error::RuntimeError(format!("http.serve bind '{bind_addr}': {e}"))
                })?;

                let local_addr = listener
                    .local_addr()
                    .map(|a| a.to_string())
                    .unwrap_or_else(|_| bind_addr.clone());
                if let Ok(wid) = std::env::var("ORBITA_WORKER_ID") {
                    println!("Orbita worker #{wid} listening on http://{local_addr}");
                } else {
                    println!("Orbita HTTP server listening on http://{local_addr}");
                }

                let graceful = GracefulShutdown::new();
                let served = Arc::new(AtomicUsize::new(0));
                // Limite de conexões simultâneas: cada uma ocupa uma task.
                let max_connections = std::env::var("ORBITA_MAX_CONNECTIONS")
                    .ok()
                    .and_then(|v| v.trim().parse::<usize>().ok())
                    .filter(|n| *n > 0)
                    .unwrap_or(DEFAULT_MAX_CONNECTIONS);
                let conn_semaphore = Arc::new(tokio::sync::Semaphore::new(max_connections));
                let mut ctrl_c = std::pin::pin!(tokio::signal::ctrl_c());

                loop {
                    let accept_res = tokio::select! {
                        res = listener.accept() => res,
                        _ = &mut ctrl_c => {
                            println!("\nOrbita HTTP server shutting down gracefully...");
                            break;
                        }
                    };

                    let (stream, peer_addr) = match accept_res {
                        Ok(pair) => pair,
                        Err(e) => {
                            eprintln!("HTTP accept error: {e}");
                            continue;
                        }
                    };

                    let io = TokioIo::new(stream);
                    let lua_conn = lua.clone();
                    let handler_conn = handler.clone();
                    let ws_conn = ws_handler.clone();
                    let served_conn = served.clone();
                    let remote_ip = peer_addr.ip().to_string();

                    let service = service_fn(move |req: Request<Incoming>| {
                        let lua_req = lua_conn.clone();
                        let handler_req = handler_conn.clone();
                        let ws_req = ws_conn.clone();
                        let served_req = served_conn.clone();
                        let ip = remote_ip.clone();
                        async move {
                            served_req.fetch_add(1, Ordering::Relaxed);
                            if let Some(ws_fn) = ws_req {
                                if hyper_tungstenite::is_upgrade_request(&req) {
                                    return Ok::<_, std::convert::Infallible>(
                                        handle_ws_upgrade(lua_req, req, ws_fn, ip),
                                    );
                                }
                            }
                            Ok::<_, std::convert::Infallible>(
                                handle_hyper_request(
                                    lua_req,
                                    req,
                                    handler_req,
                                    max_body_size,
                                    ip,
                                    compress,
                                    compress_min_bytes,
                                )
                                .await,
                            )
                        }
                    });

                    let mut builder = AutoServerBuilder::new(TokioExecutor::new());
                    builder
                        .http1()
                        .timer(hyper_util::rt::TokioTimer::new())
                        .header_read_timeout(Duration::from_secs(15));
                    let conn = builder
                        .serve_connection_with_upgrades(io, service)
                        .into_owned();
                    let watched = graceful.watch(conn);

                    // Cada conexão ocupa uma task. Sem um semáforo, um
                    // atacante abre conexões até esgotar os recursos do
                    // processo. O limite é aplicado *antes* do spawn.
                    let conn_permit = conn_semaphore.clone().acquire_owned().await.ok();
                    let handle = tokio::spawn(async move {
                        let _permit = conn_permit;
                        if let Err(e) = watched.await {
                            let msg = e.to_string();
                            if !msg.contains("connection closed before message completed") {
                                eprintln!("HTTP connection error: {msg}");
                            }
                        }
                    });

                    if let Some(limit) = max_requests {
                        let _ = handle.await;
                        if served.load(Ordering::Relaxed) >= limit {
                            break;
                        }
                    }
                }

                // Drena conexões em andamento por até 5 segundos no shutdown
                let _ = tokio::time::timeout(Duration::from_secs(5), graceful.shutdown()).await;
                Ok(())
            }
        })?,
    )?;

    Ok(t)
}

async fn bind_reuseport_listener(bind_addr: &str) -> std::io::Result<TcpListener> {
    let sock_addr: std::net::SocketAddr = bind_addr.parse().map_err(|e| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("invalid addr: {e}"),
        )
    })?;
    let domain = if sock_addr.is_ipv6() {
        socket2::Domain::IPV6
    } else {
        socket2::Domain::IPV4
    };
    let socket = socket2::Socket::new(domain, socket2::Type::STREAM, Some(socket2::Protocol::TCP))?;
    socket.set_reuse_address(true)?;
    #[cfg(unix)]
    socket.set_reuse_port(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&sock_addr.into())?;
    socket.listen(1024)?;
    TcpListener::from_std(socket.into())
}

type WsStream =
    hyper_tungstenite::WebSocketStream<hyper_util::rt::TokioIo<hyper::upgrade::Upgraded>>;

struct WsSocket {
    stream: Arc<tokio::sync::Mutex<WsStream>>,
}

impl UserData for WsSocket {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_async_method("send", |_, this, msg: String| async move {
            let mut guard = this.stream.lock().await;
            guard
                .send(hyper_tungstenite::tungstenite::Message::Text(msg.into()))
                .await
                .map_err(|e| mlua::Error::RuntimeError(format!("ws.send: {e}")))?;
            Ok(true)
        });

        methods.add_async_method("recv", |lua, this, ()| async move {
            let mut guard = this.stream.lock().await;
            while let Some(item) = guard.next().await {
                match item {
                    Ok(hyper_tungstenite::tungstenite::Message::Text(txt)) => {
                        return Ok(Value::String(lua.create_string(txt.as_bytes())?));
                    }
                    Ok(hyper_tungstenite::tungstenite::Message::Binary(bin)) => {
                        return Ok(Value::String(lua.create_string(&bin)?));
                    }
                    Ok(hyper_tungstenite::tungstenite::Message::Close(_)) => {
                        return Ok(Value::Nil);
                    }
                    Ok(_) => continue,
                    Err(_) => return Ok(Value::Nil),
                }
            }
            Ok(Value::Nil)
        });

        methods.add_async_method("close", |_, this, ()| async move {
            let mut guard = this.stream.lock().await;
            let _ = guard.close(None).await;
            Ok(())
        });
    }
}

fn handle_ws_upgrade(
    lua: Lua,
    req: Request<Incoming>,
    ws_fn: Function,
    remote_ip: String,
) -> Response<Full<Bytes>> {
    let path = req.uri().path().to_string();
    let query_str = req.uri().query().unwrap_or("").to_string();
    match hyper_tungstenite::upgrade(req, None) {
        Ok((resp, websocket)) => {
            tokio::spawn(async move {
                if let Ok(ws_stream) = websocket.await {
                    if let Ok(req_tbl) = lua.create_table_with_capacity(0, 3) {
                        let _ = req_tbl.raw_set("path", path);
                        let _ = req_tbl.raw_set("query_string", query_str);
                        let _ = req_tbl.raw_set("remote_addr", remote_ip);
                        let socket = WsSocket {
                            stream: Arc::new(tokio::sync::Mutex::new(ws_stream)),
                        };
                        if let Ok(ud) = lua.create_userdata(socket) {
                            if let Err(e) = ws_fn.call_async::<Value>((ud, req_tbl)).await {
                                eprintln!("WebSocket handler error: {e}");
                            }
                        }
                    }
                }
            });
            resp.map(|_| Full::new(Bytes::new()))
        }
        Err(e) => plain_error_response(400, &format!("WebSocket upgrade failed: {e}")),
    }
}

async fn handle_hyper_request(
    lua: Lua,
    req: Request<Incoming>,
    handler: Function,
    max_body_size: usize,
    remote_ip: String,
    compress: bool,
    compress_min_bytes: usize,
) -> Response<Full<Bytes>> {
    let req_start = std::time::Instant::now();
    let http_metrics = crate::runtime::observability::metrics();
    http_metrics.in_flight.fetch_add(1, Ordering::Relaxed);
    let resp = handle_hyper_request_inner(
        lua,
        req,
        handler,
        max_body_size,
        remote_ip,
        compress,
        compress_min_bytes,
    )
    .await;
    http_metrics.in_flight.fetch_sub(1, Ordering::Relaxed);
    http_metrics.record(
        resp.status().as_u16(),
        req_start.elapsed().as_micros() as u64,
    );
    resp
}

async fn handle_hyper_request_inner(
    lua: Lua,
    req: Request<Incoming>,
    handler: Function,
    max_body_size: usize,
    remote_ip: String,
    compress: bool,
    compress_min_bytes: usize,
) -> Response<Full<Bytes>> {
    let method = req.method().as_str().to_string();
    let path = req.uri().path().to_string();
    let query_str = req.uri().query().unwrap_or("").to_string();

    let mut accepts_gzip = false;
    let headers_tbl = match lua.create_table_with_capacity(0, req.headers().len()) {
        Ok(t) => t,
        Err(e) => return plain_error_response(500, &e.to_string()),
    };

    for (k, v) in req.headers() {
        // Hyper HeaderName::as_str() is already guaranteed lowercase
        let key = k.as_str();
        // A header value that is not valid ASCII (or contains bytes that are
        // not allowed in a header) used to be dropped **silently**, so
        // `ctx.headers["x-token"]` would be `nil` and an auth check written
        // against it would pass empty instead of failing. Non-ASCII values
        // are now exposed with their raw bytes.
        let val = match v.to_str() {
            Ok(text) => text.to_string(),
            Err(_) => String::from_utf8_lossy(v.as_bytes()).into_owned(),
        };
        if compress && key == "accept-encoding" && val.contains("gzip") {
            accepts_gzip = true;
        }
        let _ = headers_tbl.raw_set(key, val);
    }

    // Lê body binário com limite de tamanho (proteção contra DoS / OOM + uploads binários intactos)
    //
    // O limite de bytes não impede um *trickle*: o cliente envia os headers
    // depressa e vai despejando o body aos poucos, retendo a conexão
    // indefinidamente. Um prazo de leitura fecha essa janela.
    let limited_body = Limited::new(req.into_body(), max_body_size);
    let body_bytes = match tokio::time::timeout(BODY_READ_TIMEOUT, limited_body.collect()).await {
        Ok(Ok(collected)) => collected.to_bytes(),
        Ok(Err(_)) => return plain_error_response(413, "Payload Too Large"),
        Err(_) => return plain_error_response(408, "Request Timeout"),
    };
    let body_lua = if body_bytes.is_empty() {
        match lua.create_string("") {
            Ok(s) => s,
            Err(e) => return plain_error_response(500, &e.to_string()),
        }
    } else {
        match lua.create_string(&body_bytes) {
            Ok(s) => s,
            Err(e) => return plain_error_response(500, &e.to_string()),
        }
    };

    let query_tbl = match lua.create_table() {
        Ok(t) => t,
        Err(e) => return plain_error_response(500, &e.to_string()),
    };
    if !query_str.is_empty() {
        for pair in query_str.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                let _ = query_tbl.raw_set(k, v);
            } else if !pair.is_empty() {
                let _ = query_tbl.raw_set(pair, "");
            }
        }
    }

    let req_tbl = match lua.create_table_with_capacity(0, 8) {
        Ok(t) => t,
        Err(e) => return plain_error_response(500, &e.to_string()),
    };
    let _ = req_tbl.raw_set("method", method);
    let _ = req_tbl.raw_set("path", path);
    let _ = req_tbl.raw_set("remote_addr", remote_ip);
    let _ = req_tbl.raw_set("query_string", query_str);
    let _ = req_tbl.raw_set("query", query_tbl);
    let _ = req_tbl.raw_set("headers", headers_tbl);
    let _ = req_tbl.raw_set("body", body_lua);

    // Um handler pendurado consome a conexão e a task indefinidamente.
    let res_val = match tokio::time::timeout(
        HANDLER_TIMEOUT,
        crate::runtime::context::with_task_context(handler.call_async::<Value>(req_tbl)),
    )
    .await
    {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(e)) => Err(e),
        Err(_) => {
            return plain_error_response(504, "Gateway Timeout");
        }
    };
    let res_val = match res_val {
        Ok(v) => v,
        Err(e) => {
            eprintln!("HTTP handler error: {e}");
            return plain_error_response(500, &format!("Internal Server Error: {e}"));
        }
    };

    let (status, content_type, extra_headers, mut resp_body) = match extract_http_response(res_val)
    {
        Ok(tuple) => tuple,
        Err(e) => return plain_error_response(500, &format!("Response error: {e}")),
    };

    let mut gzipped = false;
    if compress
        && accepts_gzip
        && resp_body.len() >= compress_min_bytes
        && is_compressible_mime(&content_type)
    {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
        if encoder.write_all(&resp_body).is_ok()
            && let Ok(compressed) = encoder.finish()
            && compressed.len() < resp_body.len()
        {
            resp_body = compressed;
            gzipped = true;
        }
    }

    let status_code = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
    let mut builder = Response::builder()
        .status(status_code)
        .header(hyper::header::CONTENT_TYPE, content_type);

    if gzipped {
        builder = builder
            .header(hyper::header::CONTENT_ENCODING, "gzip")
            .header(hyper::header::VARY, "Accept-Encoding");
    }

    for (k, v) in extra_headers {
        if let (Ok(name), Ok(val)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(&v),
        ) {
            builder = builder.header(name, val);
        }
    }

    builder
        .body(Full::new(Bytes::from(resp_body)))
        .unwrap_or_else(|_| plain_error_response(500, "Failed to build HTTP response"))
}

fn is_compressible_mime(ct: &str) -> bool {
    let lower = ct.to_ascii_lowercase();
    lower.starts_with("text/")
        || lower.contains("application/json")
        || lower.contains("application/javascript")
        || lower.contains("image/svg+xml")
        || lower.contains("application/xml")
}

fn plain_error_response(status: u16, msg: &str) -> Response<Full<Bytes>> {
    Response::builder()
        .status(StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR))
        .header(hyper::header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(Full::new(Bytes::from(msg.to_string())))
        .unwrap()
}

fn prepend_doctype_if_html(html: String) -> String {
    let trimmed = html.trim_start();
    if trimmed.len() >= 5 && trimmed[..5].eq_ignore_ascii_case("<html") {
        format!("<!DOCTYPE html>{html}")
    } else {
        html
    }
}

fn extract_http_response(val: Value) -> LuaResult<(u16, String, Vec<(String, String)>, Vec<u8>)> {
    match val {
        Value::String(s) => {
            let bytes = s.as_bytes().to_vec();
            let ct = if let Ok(text) = std::str::from_utf8(&bytes)
                && text.trim_start().starts_with('<')
            {
                "text/html; charset=utf-8"
            } else {
                "text/plain; charset=utf-8"
            };
            Ok((200, ct.to_string(), Vec::new(), bytes))
        }
        Value::Table(tbl) => {
            // Se retornou diretamente um VNode de .luax / ob:html
            if tbl.get::<bool>("__orb_vnode").unwrap_or(false) {
                let html = prepend_doctype_if_html(render_vnode(&Value::Table(tbl))?);
                return Ok((
                    200,
                    "text/html; charset=utf-8".to_string(),
                    Vec::new(),
                    html.into_bytes(),
                ));
            }

            let status = tbl.get::<u16>("status").unwrap_or(200);
            let mut content_type = "text/plain; charset=utf-8".to_string();
            let mut extra = Vec::new();
            if let Ok(hdrs) = tbl.get::<Table>("headers") {
                for pair in hdrs.pairs::<String, Value>() {
                    let (k, v) = pair?;
                    match v {
                        Value::String(s) => {
                            let sv = s.to_str()?.to_string();
                            if k.eq_ignore_ascii_case("content-type") {
                                content_type = sv;
                            } else {
                                extra.push((k, sv));
                            }
                        }
                        Value::Table(arr) => {
                            // Suporte a múltiplos headers com mesmo nome (ex: Set-Cookie)
                            let len = arr.raw_len();
                            for i in 1..=len {
                                if let Ok(s) = arr.raw_get::<String>(i) {
                                    extra.push((k.clone(), s));
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }

            let body_val = tbl.get::<Value>("body").unwrap_or(Value::Nil);
            let body = match body_val {
                Value::String(s) => s.as_bytes().to_vec(),
                Value::Table(bt) if bt.get::<bool>("__orb_vnode").unwrap_or(false) => {
                    if content_type == "text/plain; charset=utf-8" {
                        content_type = "text/html; charset=utf-8".to_string();
                    }
                    prepend_doctype_if_html(render_vnode(&Value::Table(bt))?).into_bytes()
                }
                Value::Nil => Vec::new(),
                other => format!("{other:?}").into_bytes(),
            };

            Ok((status, content_type, extra, body))
        }
        Value::Nil => Ok((
            204,
            "text/plain; charset=utf-8".to_string(),
            Vec::new(),
            Vec::new(),
        )),
        other => Ok((
            200,
            "text/plain; charset=utf-8".to_string(),
            Vec::new(),
            format!("{other:?}").into_bytes(),
        )),
    }
}

// ============================================================================
// orb:sqlite (rusqlite bundled — prepared statement cache + WAL reader pool)
// ============================================================================

struct SqliteDb {
    conn: Arc<Mutex<Option<Connection>>>,
    readers: Arc<Vec<Mutex<Connection>>>,
    reader_idx: Arc<AtomicUsize>,
}

fn query_uses_writer(sql: &str) -> bool {
    let trimmed = sql.trim_start();
    // Statements that depend on writer connection state or mutate DB
    let upper: String = trimmed
        .chars()
        .take(24)
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if upper.starts_with("PRAGMA")
        || upper.starts_with("INSERT")
        || upper.starts_with("UPDATE")
        || upper.starts_with("DELETE")
        || upper.starts_with("CREATE")
        || upper.starts_with("DROP")
        || upper.starts_with("ALTER")
        || upper.starts_with("BEGIN")
        || upper.starts_with("COMMIT")
        || upper.starts_with("ROLLBACK")
    {
        return true;
    }
    let lower = sql.to_ascii_lowercase();
    lower.contains("last_insert_rowid") || lower.contains("changes()")
}

fn run_cached_query(
    lua: &Lua,
    conn: &Connection,
    sql: &str,
    sql_params: &[SqlValue],
) -> LuaResult<Table> {
    let mut stmt = conn
        .prepare_cached(sql)
        .map_err(|e| mlua::Error::RuntimeError(format!("sqlite.query prepare: {e}")))?;

    let col_count = stmt.column_count();
    let mut col_keys: Vec<mlua::String> = Vec::with_capacity(col_count);
    for i in 0..col_count {
        let name = stmt.column_name(i).unwrap_or("");
        col_keys.push(lua.create_string(name)?);
    }

    let mut rows = stmt
        .query(rusqlite::params_from_iter(sql_params.iter()))
        .map_err(|e| mlua::Error::RuntimeError(format!("sqlite.query: {e}")))?;

    let result = lua.create_table()?;
    let mut row_idx = 1usize;

    while let Some(row) = rows
        .next()
        .map_err(|e| mlua::Error::RuntimeError(format!("sqlite.query row: {e}")))?
    {
        let row_tbl = lua.create_table_with_capacity(0, col_count)?;
        for (i, col_key) in col_keys.iter().enumerate() {
            let val = row
                .get_ref(i)
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            let lua_val = match val {
                rusqlite::types::ValueRef::Null => Value::Nil,
                rusqlite::types::ValueRef::Integer(n) => {
                    if n >= i32::MIN as i64 && n <= i32::MAX as i64 {
                        Value::Integer(n as i32)
                    } else {
                        Value::Number(n as f64)
                    }
                }
                rusqlite::types::ValueRef::Real(f) => Value::Number(f),
                rusqlite::types::ValueRef::Text(bytes) => Value::String(lua.create_string(bytes)?),
                rusqlite::types::ValueRef::Blob(bytes) => Value::String(lua.create_string(bytes)?),
            };
            row_tbl.raw_set(col_key.clone(), lua_val)?;
        }
        result.raw_set(row_idx, row_tbl)?;
        row_idx += 1;
    }

    Ok(result)
}

impl UserData for SqliteDb {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("exec", |_, this, (sql, params): (String, Option<Table>)| {
            let guard = this
                .conn
                .lock()
                .map_err(|_| mlua::Error::RuntimeError("sqlite lock poisoned".to_string()))?;
            let conn = guard
                .as_ref()
                .ok_or_else(|| mlua::Error::RuntimeError("conexão sqlite fechada".to_string()))?;

            let sql_params = lua_table_to_sql_params(params)?;
            let mut stmt = conn
                .prepare_cached(&sql)
                .map_err(|e| mlua::Error::RuntimeError(format!("sqlite.exec: {e}")))?;
            let changed = stmt
                .execute(rusqlite::params_from_iter(sql_params.iter()))
                .map_err(|e| mlua::Error::RuntimeError(format!("sqlite.exec: {e}")))?;
            Ok(changed)
        });

        methods.add_method(
            "query",
            |lua, this, (sql, params): (String, Option<Table>)| {
                let sql_params = lua_table_to_sql_params(params)?;

                if !this.readers.is_empty() && !query_uses_writer(&sql) {
                    let idx = this.reader_idx.fetch_add(1, Ordering::Relaxed) % this.readers.len();
                    let guard = this.readers[idx].lock().map_err(|_| {
                        mlua::Error::RuntimeError("sqlite reader lock poisoned".to_string())
                    })?;
                    return run_cached_query(lua, &guard, &sql, &sql_params);
                }

                let guard = this
                    .conn
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("sqlite lock poisoned".to_string()))?;
                let conn = guard.as_ref().ok_or_else(|| {
                    mlua::Error::RuntimeError("conexão sqlite fechada".to_string())
                })?;

                run_cached_query(lua, conn, &sql, &sql_params)
            },
        );

        methods.add_method("close", |_, this, ()| {
            let mut guard = this
                .conn
                .lock()
                .map_err(|_| mlua::Error::RuntimeError("sqlite lock poisoned".to_string()))?;
            *guard = None;
            Ok(())
        });
    }
}

fn lua_table_to_sql_params(params: Option<Table>) -> LuaResult<Vec<SqlValue>> {
    let mut out = Vec::new();
    let Some(tbl) = params else {
        return Ok(out);
    };
    let len = tbl.raw_len();
    for i in 1..=len {
        let v: Value = tbl.raw_get(i)?;
        let sv = match v {
            Value::Nil => SqlValue::Null,
            Value::Boolean(b) => SqlValue::Integer(if b { 1 } else { 0 }),
            Value::Integer(n) => SqlValue::Integer(n as i64),
            Value::Number(f) => SqlValue::Real(f),
            Value::String(s) => SqlValue::Text(s.to_str()?.to_string()),
            other => SqlValue::Text(format!("{other:?}")),
        };
        out.push(sv);
    }
    Ok(out)
}

fn build_sqlite_module(lua: &Lua, ctx: RuntimeContext) -> LuaResult<Table> {
    let t = lua.create_table()?;
    let perms = ctx.permissions.clone();

    t.set(
        "open",
        lua.create_function(move |_, path: Option<String>| {
            let target = path.unwrap_or_else(|| ":memory:".to_string());
            let conn = if target == ":memory:" {
                Connection::open_in_memory()
            } else {
                let p = Path::new(&target);
                perms
                    .check_read(p)
                    .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                perms
                    .check_write(p)
                    .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                Connection::open(p)
            }
            .map_err(|e| mlua::Error::RuntimeError(format!("sqlite.open('{target}'): {e}")))?;

            let mut readers = Vec::new();
            if target != ":memory:" {
                let _ = conn.execute_batch(
                    "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA busy_timeout=5000; PRAGMA cache_size=-16000; PRAGMA temp_store=MEMORY;",
                );
                let p = Path::new(&target);
                for _ in 0..4 {
                    if let Ok(rconn) = Connection::open_with_flags(
                        p,
                        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
                            | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
                    ) {
                        let _ = rconn.execute_batch(
                            "PRAGMA busy_timeout=5000; PRAGMA cache_size=-16000; PRAGMA temp_store=MEMORY;",
                        );
                        readers.push(Mutex::new(rconn));
                    }
                }
            }

            Ok(SqliteDb {
                conn: Arc::new(Mutex::new(Some(conn))),
                readers: Arc::new(readers),
                reader_idx: Arc::new(AtomicUsize::new(0)),
            })
        })?,
    )?;

    Ok(t)
}

// ============================================================================
// orb:embed (estilo Go //go:embed)
// ============================================================================

fn build_embed_module(lua: &Lua, ctx: RuntimeContext) -> LuaResult<Table> {
    let t = lua.create_table()?;

    let embedded = ctx.embedded_files.clone();
    let project_dir = ctx.project_dir.clone();
    t.set(
        "read",
        lua.create_function(move |_, rel_path: String| {
            let norm = rel_path.trim_start_matches("./").replace('\\', "/");
            if let Some(ref map) = embedded {
                let key = format!("__embed__/{norm}");
                if let Some(bytes) = map.get(&key).or_else(|| map.get(&norm)) {
                    return Ok(String::from_utf8_lossy(bytes).to_string());
                }
                return Err(mlua::Error::RuntimeError(format!(
                    "embedded file '{rel_path}' not found in binary"
                )));
            }
            // Modo desenvolvimento: lê diretamente da pasta do projeto
            let full = project_dir.join(&norm);
            std::fs::read_to_string(&full)
                .map_err(|e| mlua::Error::RuntimeError(format!("embed.read('{rel_path}'): {e}")))
        })?,
    )?;

    let embedded = ctx.embedded_files.clone();
    let project_dir = ctx.project_dir.clone();
    t.set(
        "exists",
        lua.create_function(move |_, rel_path: String| {
            let norm = rel_path.trim_start_matches("./").replace('\\', "/");
            if let Some(ref map) = embedded {
                let key = format!("__embed__/{norm}");
                return Ok(map.contains_key(&key) || map.contains_key(&norm));
            }
            Ok(project_dir.join(&norm).exists())
        })?,
    )?;

    let embedded = ctx.embedded_files.clone();
    t.set(
        "list",
        lua.create_function(move |lua, ()| {
            let list = lua.create_table()?;
            if let Some(ref map) = embedded {
                let mut keys: Vec<&str> = map
                    .keys()
                    .filter_map(|k| k.strip_prefix("__embed__/"))
                    .collect();
                keys.sort();
                for (i, k) in keys.into_iter().enumerate() {
                    list.set(i + 1, k)?;
                }
            }
            Ok(list)
        })?,
    )?;

    Ok(t)
}

// ============================================================================
// orb:html (SSR para .luax / JSX em Lua)
// ============================================================================

pub fn build_html_module(lua: &Lua, ctx: RuntimeContext) -> LuaResult<Table> {
    let t = lua.create_table()?;

    t.set("jsx", create_jsx_fn(lua)?)?;
    t.set(
        "render",
        lua.create_function(|_, node: Value| render_vnode(&node))?,
    )?;
    t.set(
        "escape",
        lua.create_function(|_, text: String| Ok(escape_html(&text)))?,
    )?;
    // Escaping for a JavaScript string literal.
    //
    // `escape_html` is not enough inside `<script>`: `</script>` still closes
    // the element, and a quote still ends the literal.
    t.set(
        "escape_js",
        lua.create_function(|_, text: String| Ok(escape_js(&text)))?,
    )?;
    // Escaping for a URL attribute, rejecting dangerous schemes.
    t.set(
        "escape_url",
        lua.create_function(|_, url: String| Ok(escape_url(&url)))?,
    )?;
    t.set(
        "raw",
        lua.create_function(|lua, raw_html: String| {
            let node = lua.create_table()?;
            node.set("__orb_vnode", true)?;
            node.set("__orb_raw", true)?;
            node.set("html", raw_html)?;
            Ok(Value::Table(node))
        })?,
    )?;
    let ctx_inline = ctx.clone();
    t.set(
        "render_template",
        lua.create_function(move |lua, (raw_tpl, data): (String, Option<Table>)| {
            let compiled = crate::runtime::cache::get_or_compile_inline_template(
                &raw_tpl,
                "@inline_template",
            )?;
            render_compiled_template(lua, &compiled, data, "@inline_template", Some(&ctx_inline))
        })?,
    )?;

    let ctx_tpl = ctx.clone();
    t.set(
        "template",
        lua.create_function(move |lua, (rel_path, data): (String, Option<Table>)| {
            let (compiled, chunk_name) =
                crate::runtime::cache::get_or_compile_template_file(&ctx_tpl, &rel_path)?;
            render_compiled_template(lua, &compiled, data, &chunk_name, Some(&ctx_tpl))
        })?,
    )?;

    let ctx_asset = ctx.clone();
    t.set(
        "asset",
        lua.create_function(move |_, path: String| {
            Ok(crate::runtime::cache::resolve_asset_url(&ctx_asset, &path))
        })?,
    )?;
    t.set(
        "island",
        lua.create_function(
            |lua, (name, props, fallback): (String, Option<Value>, Option<Value>)| {
                let props_tbl = lua.create_table()?;
                props_tbl.set("data-orb-island", name)?;
                if let Some(p) = props {
                    let json_val: serde_json::Value = lua.from_value(p)?;
                    let encoded = serde_json::to_string(&json_val).map_err(|e| {
                        mlua::Error::RuntimeError(format!("html.island props: {e}"))
                    })?;
                    props_tbl.set("data-orb-props", encoded)?;
                }
                let children = lua.create_table()?;
                if let Some(fb) = fallback {
                    children.set(1, fb)?;
                }
                let node = lua.create_table()?;
                node.set("__orb_vnode", true)?;
                node.set("tag", "div")?;
                node.set("props", props_tbl)?;
                node.set("children", children)?;
                Ok(Value::Table(node))
            },
        )?,
    )?;

    Ok(t)
}

pub fn create_jsx_fn(lua: &Lua) -> LuaResult<Function> {
    lua.create_function(
        |lua, (tag, props, children): (Value, Option<Table>, Option<Table>)| {
            let props_tbl = match props {
                Some(p) => p,
                None => lua.create_table()?,
            };
            let children_tbl = match children {
                Some(c) => c,
                None => lua.create_table()?,
            };

            // Se a tag for um componente (função Lua), invoca o componente com props + children
            if let Value::Function(func) = tag {
                props_tbl.set("children", children_tbl)?;
                return func.call::<Value>(props_tbl);
            }

            let node = lua.create_table()?;
            node.set("__orb_vnode", true)?;
            node.set("tag", tag)?;
            node.set("props", props_tbl)?;
            node.set("children", children_tbl)?;
            Ok(Value::Table(node))
        },
    )
}

pub fn render_vnode(val: &Value) -> LuaResult<String> {
    match val {
        Value::Nil | Value::Boolean(false) => Ok(String::new()),
        Value::Boolean(true) => Ok(String::new()),
        Value::Integer(n) => Ok(n.to_string()),
        Value::Number(f) => Ok(f.to_string()),
        Value::String(s) => Ok(escape_html(&s.to_str()?)),
        Value::Table(tbl) => {
            if !tbl.get::<bool>("__orb_vnode").unwrap_or(false) {
                // Array de filhos
                let mut out = String::new();
                let len = tbl.raw_len();
                for i in 1..=len {
                    let item: Value = tbl.raw_get(i)?;
                    out.push_str(&render_vnode(&item)?);
                }
                return Ok(out);
            }

            if tbl.get::<bool>("__orb_raw").unwrap_or(false) {
                return Ok(tbl.get::<String>("html").unwrap_or_default());
            }

            let tag = tbl.get::<String>("tag").unwrap_or_default();
            let children_val = tbl.get::<Value>("children").unwrap_or(Value::Nil);

            // Fragmento (<>...</>)
            if tag.is_empty() {
                return render_vnode(&children_val);
            }

            let mut out = String::new();
            out.push('<');
            out.push_str(&tag);

            if let Ok(props) = tbl.get::<Table>("props") {
                let mut pairs: Vec<(String, Value)> = Vec::new();
                for pair in props.pairs::<String, Value>() {
                    let (k, v) = pair?;
                    if k != "children" {
                        pairs.push((k, v));
                    }
                }
                pairs.sort_by(|a, b| a.0.cmp(&b.0));

                for (k, v) in pairs {
                    match v {
                        Value::Boolean(true) => {
                            out.push(' ');
                            out.push_str(&k);
                        }
                        Value::Boolean(false) | Value::Nil => {}
                        Value::String(s) => {
                            out.push(' ');
                            out.push_str(&k);
                            out.push_str("=\"");
                            out.push_str(&escape_html(&s.to_str()?));
                            out.push('"');
                        }
                        Value::Integer(n) => {
                            out.push_str(&format!(" {k}=\"{n}\""));
                        }
                        Value::Number(f) => {
                            out.push_str(&format!(" {k}=\"{f}\""));
                        }
                        _ => {}
                    }
                }
            }

            if is_void_tag(&tag) {
                out.push_str(" />");
                return Ok(out);
            }

            out.push('>');
            out.push_str(&render_vnode(&children_val)?);
            out.push_str("</");
            out.push_str(&tag);
            out.push('>');
            Ok(out)
        }
        other => Ok(escape_html(&format!("{other:?}"))),
    }
}

fn is_void_tag(tag: &str) -> bool {
    matches!(
        tag.to_ascii_lowercase().as_str(),
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

/// Escapes a string for use inside a JavaScript string literal.
///
/// `escape_html` is not enough in a `<script>` block: `</script>` closes the
/// element whatever the escaping, and a quote still terminates the literal.
pub fn escape_js(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\'' => out.push_str("\\'"),
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            c => out.push(c),
        }
    }
    out
}

/// Escapes a URL for use in an `href`/`src` attribute.
///
/// A URL whose scheme is not `http`, `https`, `mailto` or a relative path is
/// rejected: `javascript:` and `data:` are the usual XSS vectors.
pub fn escape_url(input: &str) -> String {
    let trimmed = input.trim();
    let lowered = trimmed.to_ascii_lowercase();
    let scheme_ok = lowered.starts_with("http://")
        || lowered.starts_with("https://")
        || lowered.starts_with("mailto:")
        || lowered.starts_with('/')
        || lowered.starts_with('#')
        || lowered.starts_with('?')
        || !lowered.contains(':');
    if !scheme_ok {
        return String::new();
    }
    let mut out = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        match ch {
            '"' => out.push_str("%22"),
            '\'' => out.push_str("%27"),
            '<' => out.push_str("%3C"),
            '>' => out.push_str("%3E"),
            '`' => out.push_str("%60"),
            ' ' => out.push_str("%20"),
            c => out.push(c),
        }
    }
    out
}

pub fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

#[allow(dead_code)]
pub fn render_html_template(
    lua: &Lua,
    template_src: &str,
    data: Option<Table>,
    chunk_name: &str,
) -> LuaResult<String> {
    let compiled = crate::runtime::cache::get_or_compile_inline_template(template_src, chunk_name)?;
    render_compiled_template(lua, &compiled, data, chunk_name, None)
}

struct TemplateBytecodeCache {
    funcs: HashMap<String, mlua::RegistryKey>,
}

fn get_or_init_template_helpers(lua: &Lua, ctx: Option<&RuntimeContext>) -> LuaResult<Table> {
    const REG_KEY: &str = "__orb_tpl_helpers_mt";
    if let Ok(mt) = lua.named_registry_value::<Table>(REG_KEY) {
        return Ok(mt);
    }

    let helpers = lua.create_table_with_capacity(0, 6)?;
    let globals_mt = lua.create_table_with_capacity(0, 1)?;
    globals_mt.raw_set("__index", lua.globals())?;
    helpers.set_metatable(Some(globals_mt));

    if let Some(runtime_ctx) = ctx {
        let ctx_asset = runtime_ctx.clone();
        helpers.raw_set(
            "asset",
            lua.create_function(move |_, path: String| {
                Ok(crate::runtime::cache::resolve_asset_url(&ctx_asset, &path))
            })?,
        )?;
    }

    // Zero-alloc fast path: if string contains no HTML special chars, return original Lua string!
    helpers.raw_set(
        "__escape",
        lua.create_function(|lua, val: Value| match val {
            Value::Nil => Ok(Value::String(lua.create_string("")?)),
            Value::Boolean(b) => Ok(Value::String(lua.create_string(if b {
                "true"
            } else {
                "false"
            })?)),
            Value::Integer(n) => Ok(Value::String(lua.create_string(n.to_string())?)),
            Value::Number(f) => Ok(Value::String(lua.create_string(f.to_string())?)),
            Value::String(s) => {
                let bytes = s.as_bytes();
                let needs_escape = bytes
                    .iter()
                    .any(|&b| matches!(b, b'&' | b'<' | b'>' | b'"' | b'\''));
                if !needs_escape {
                    Ok(Value::String(s))
                } else {
                    let text = std::str::from_utf8(&bytes).unwrap_or("");
                    Ok(Value::String(lua.create_string(escape_html(text))?))
                }
            }
            other => Ok(Value::String(
                lua.create_string(escape_html(&format!("{other:?}")))?,
            )),
        })?,
    )?;

    helpers.raw_set(
        "__attr",
        lua.create_function(|_, (name, val): (String, Value)| match val {
            Value::Nil | Value::Boolean(false) => Ok(String::new()),
            Value::Boolean(true) => Ok(format!(" {name}")),
            Value::Integer(n) => Ok(format!(" {name}=\"{n}\"")),
            Value::Number(f) => Ok(format!(" {name}=\"{f}\"")),
            Value::String(s) => Ok(format!(" {name}=\"{}\"", escape_html(&s.to_str()?))),
            other => Ok(format!(
                " {name}=\"{}\"",
                escape_html(&format!("{other:?}"))
            )),
        })?,
    )?;

    helpers.raw_set(
        "__render_comp",
        lua.create_function(|_, (comp, props): (Value, Table)| match comp {
            Value::Function(func) => {
                let res = func.call::<Value>(props)?;
                match res {
                    // A string returned by a component is **text**: it is
                    // escaped like any other interpolated value. A component
                    // that legitimately produces markup returns
                    // `html.raw(...)` (or a vnode), which is emitted as is.
                    Value::String(s) => Ok(escape_html(&s.to_str()?)),
                    other => render_vnode(&other),
                }
            }
            other => Err(mlua::Error::RuntimeError(format!(
                "template component is not callable: {other:?}"
            ))),
        })?,
    )?;

    let mt = lua.create_table_with_capacity(0, 1)?;
    mt.raw_set("__index", helpers)?;
    lua.set_named_registry_value(REG_KEY, mt.clone())?;
    Ok(mt)
}

pub fn render_compiled_template(
    lua: &Lua,
    compiled: &str,
    data: Option<Table>,
    chunk_name: &str,
    ctx: Option<&RuntimeContext>,
) -> LuaResult<String> {
    let mt = get_or_init_template_helpers(lua, ctx)?;
    let env = match data {
        Some(d) => d,
        None => lua.create_table()?,
    };
    env.set_metatable(Some(mt));

    let is_watch = crate::watch::watch_boot_id() > 0;
    if !is_watch {
        // Look up compiled Luau bytecode function in Lua app_data (zero re-parse/re-compile!)
        let cached_fn: Option<Function> = {
            if let Some(cache) = lua.app_data_ref::<TemplateBytecodeCache>() {
                if let Some(key) = cache.funcs.get(chunk_name) {
                    lua.registry_value::<Function>(key).ok()
                } else {
                    None
                }
            } else {
                None
            }
        };

        let func = if let Some(f) = cached_fn {
            f
        } else {
            let f = lua.load(compiled).set_name(chunk_name).into_function()?;
            let key = lua.create_registry_value(f.clone())?;
            if let Some(mut cache) = lua.app_data_mut::<TemplateBytecodeCache>() {
                cache.funcs.insert(chunk_name.to_string(), key);
            } else {
                let mut funcs = HashMap::new();
                funcs.insert(chunk_name.to_string(), key);
                lua.set_app_data(TemplateBytecodeCache { funcs });
            }
            f
        };

        func.set_environment(env)?;
        return func.call::<String>(());
    }

    lua.load(compiled)
        .set_name(chunk_name)
        .set_environment(env)
        .eval::<String>()
}

// ============================================================================
// orb:crypto
// ============================================================================

fn build_crypto_module(lua: &Lua) -> LuaResult<Table> {
    let t = lua.create_table()?;

    t.set(
        "sha256",
        lua.create_function(|_, data: mlua::String| {
            let mut hasher = Sha256::new();
            hasher.update(&data.as_bytes());
            Ok(hex::encode(hasher.finalize()))
        })?,
    )?;

    t.set(
        "hex_encode",
        lua.create_function(|_, data: mlua::String| Ok(hex::encode(&data.as_bytes())))?,
    )?;

    t.set(
        "random_hex",
        lua.create_function(|_, len: Option<usize>| {
            let n = len.unwrap_or(32).clamp(1, 256);
            let bytes = generate_random_bytes(n);
            Ok(hex::encode(bytes))
        })?,
    )?;

    t.set(
        "hash_password",
        lua.create_function(|_, password: String| {
            let salt_bytes = generate_random_bytes(16);
            let salt = SaltString::encode_b64(&salt_bytes).map_err(|e| {
                mlua::Error::RuntimeError(format!("crypto.hash_password salt: {e}"))
            })?;
            let hash = Argon2::default()
                .hash_password(password.as_bytes(), &salt)
                .map_err(|e| mlua::Error::RuntimeError(format!("crypto.hash_password: {e}")))?;
            Ok(hash.to_string())
        })?,
    )?;

    // Whether a stored hash should be upgraded.
    //
    // Legacy `ob_sha256$…` hashes are iterated SHA-256: fast to brute-force on
    // a GPU. They are still accepted for verification (removing them would
    // lock out every existing user), but applications should re-hash the
    // password on the next successful login:
    //
    //     if crypto.verify_password(pw, user.password_hash) then
    //         if crypto.needs_rehash(user.password_hash) then
    //             user.password_hash = crypto.hash_password(pw)
    //             user:save()
    //         end
    //     end
    t.set(
        "needs_rehash",
        lua.create_function(|_, stored: String| {
            Ok(!stored.starts_with("$argon2id$") && !stored.starts_with("$argon2i$"))
        })?,
    )?;

    t.set(
        "verify_password",
        lua.create_function(|_, (password, stored): (String, String)| {
            // Padrão Argon2id (PHC format `$argon2id$...`)
            if stored.starts_with("$argon2") {
                let Ok(parsed) = PasswordHash::new(&stored) else {
                    return Ok(false);
                };
                return Ok(Argon2::default()
                    .verify_password(password.as_bytes(), &parsed)
                    .is_ok());
            }

            // Retrocompatibilidade com hashes legados `ob_sha256$...`
            let parts: Vec<&str> = stored.split('$').collect();
            if parts.len() != 4 || parts[0] != "ob_sha256" {
                return Ok(false);
            }
            let Ok(rounds) = parts[1].parse::<u32>() else {
                return Ok(false);
            };
            let Ok(salt) = hex::decode(parts[2]) else {
                return Ok(false);
            };
            let Ok(expected) = hex::decode(parts[3]) else {
                return Ok(false);
            };
            let actual = derive_password_hash(password.as_bytes(), &salt, rounds);
            if actual.len() != expected.len() {
                return Ok(false);
            }
            let mut diff = 0u8;
            for (a, b) in actual.iter().zip(expected.iter()) {
                diff |= a ^ b;
            }
            Ok(diff == 0)
        })?,
    )?;

    Ok(t)
}

pub(crate) fn generate_random_bytes(len: usize) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::io::Read;
        if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
            let mut buf = vec![0u8; len];
            if f.read_exact(&mut buf).is_ok() {
                return buf;
            }
        }
    }
    // Fallback multiplataforma usando RandomState + SystemTime + SHA-256
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    use std::time::{SystemTime, UNIX_EPOCH};

    let mut out = Vec::with_capacity(len);
    let mut counter = 0u64;
    while out.len() < len {
        let mut h = RandomState::new().build_hasher();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        h.write_u128(nanos);
        h.write_u64(counter);
        let seed = h.finish().to_le_bytes();
        let mut sha = Sha256::new();
        sha.update(seed);
        sha.update(counter.to_le_bytes());
        out.extend_from_slice(&sha.finalize());
        counter += 1;
    }
    out.truncate(len);
    out
}

fn derive_password_hash(password: &[u8], salt: &[u8], rounds: u32) -> [u8; 32] {
    let mut digest = [0u8; 32];
    let mut h = Sha256::new();
    h.update(salt);
    h.update(password);
    digest.copy_from_slice(&h.finalize());
    for _ in 1..rounds {
        let mut r = Sha256::new();
        r.update(digest);
        r.update(salt);
        r.update(password);
        digest.copy_from_slice(&r.finalize());
    }
    digest
}

// ============================================================================
// orb:path
// ============================================================================

fn build_path_module(lua: &Lua) -> LuaResult<Table> {
    let t = lua.create_table()?;

    t.set(
        "join",
        lua.create_function(|_, args: MultiValue| {
            let mut pb = PathBuf::new();
            for val in args {
                if let Value::String(s) = val {
                    pb.push(s.to_str()?.as_ref());
                }
            }
            Ok(pb.to_string_lossy().to_string())
        })?,
    )?;

    t.set(
        "dirname",
        lua.create_function(|_, p: String| {
            let parent = Path::new(&p)
                .parent()
                .map(|d| d.to_string_lossy().to_string())
                .unwrap_or_default();
            Ok(parent)
        })?,
    )?;

    t.set(
        "basename",
        lua.create_function(|_, p: String| {
            let name = Path::new(&p)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            Ok(name)
        })?,
    )?;

    t.set(
        "ext",
        lua.create_function(|_, p: String| {
            let ext = Path::new(&p)
                .extension()
                .map(|e| e.to_string_lossy().to_string())
                .unwrap_or_default();
            Ok(ext)
        })?,
    )?;

    Ok(t)
}

// ============================================================================
// orb:process
// ============================================================================

fn build_process_module(lua: &Lua, ctx: RuntimeContext) -> LuaResult<Table> {
    let t = lua.create_table()?;

    let args_tbl = lua.create_table()?;
    for (i, arg) in ctx.script_args.iter().enumerate() {
        args_tbl.set(i + 1, arg.as_str())?;
    }
    t.set("args", args_tbl)?;

    let perms = ctx.permissions.clone();
    t.set(
        "exec",
        lua.create_async_function(move |lua, (cmd, args): (String, Option<Table>)| {
            let perms = perms.clone();
            async move {
                perms
                    .check_run(&cmd)
                    .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;

                let mut arg_list = Vec::new();
                if let Some(tbl) = args {
                    let len = tbl.raw_len();
                    for i in 1..=len {
                        if let Ok(s) = tbl.raw_get::<String>(i) {
                            arg_list.push(s);
                        }
                    }
                }

                let output = tokio::process::Command::new(&cmd)
                    .args(&arg_list)
                    .output()
                    .await
                    .map_err(|e| {
                        mlua::Error::RuntimeError(format!("process.exec('{cmd}'): {e}"))
                    })?;

                let res = lua.create_table()?;
                res.set("code", output.status.code().unwrap_or(1))?;
                res.set("ok", output.status.success())?;
                res.set(
                    "stdout",
                    String::from_utf8_lossy(&output.stdout).to_string(),
                )?;
                res.set(
                    "stderr",
                    String::from_utf8_lossy(&output.stderr).to_string(),
                )?;
                Ok(res)
            }
        })?,
    )?;

    t.set(
        "exit",
        lua.create_function(|_, code: Option<i32>| -> LuaResult<()> {
            std::process::exit(code.unwrap_or(0));
        })?,
    )?;

    Ok(t)
}

// ============================================================================
// ob:config (config.toml + ENV)
// ============================================================================

fn build_config_module(lua: &Lua, ctx: RuntimeContext) -> LuaResult<Table> {
    let t = lua.create_table()?;

    let proj = ctx.project_dir.clone();
    t.set(
        "app",
        lua.create_function(move |lua, ()| {
            let cfg = crate::config::AppConfig::load(&proj);
            let out = lua.create_table()?;
            out.set("env", cfg.app.env)?;
            out.set("url", cfg.app.url)?;
            out.set("locale", cfg.app.locale)?;
            out.set("timezone", cfg.app.timezone)?;
            Ok(out)
        })?,
    )?;

    let proj = ctx.project_dir.clone();
    t.set(
        "env",
        lua.create_function(move |_, ()| Ok(crate::config::AppConfig::load(&proj).app.env))?,
    )?;

    let proj = ctx.project_dir.clone();
    t.set(
        "is_prod",
        lua.create_function(move |_, ()| Ok(crate::config::AppConfig::load(&proj).is_prod()))?,
    )?;

    let proj = ctx.project_dir.clone();
    t.set(
        "server",
        lua.create_function(move |lua, ()| {
            let cfg = crate::config::AppConfig::load(&proj);
            let out = lua.create_table()?;
            out.set("host", cfg.server.host)?;
            out.set("port", cfg.server.port)?;
            Ok(out)
        })?,
    )?;

    let proj = ctx.project_dir.clone();
    t.set(
        "database",
        lua.create_function(move |lua, ()| {
            let cfg = crate::config::AppConfig::load(&proj);
            let out = lua.create_table()?;
            out.set("path", cfg.database.path.clone())?;
            out.set("url", cfg.database.path)?;
            Ok(out)
        })?,
    )?;

    let proj = ctx.project_dir.clone();
    t.set(
        "cache",
        lua.create_function(move |lua, ()| {
            let cfg = crate::config::AppConfig::load(&proj);
            let out = lua.create_table()?;
            out.set("driver", cfg.cache.driver)?;
            out.set("path", cfg.cache.path)?;
            out.set("url", cfg.cache.url)?;
            out.set("max_entries", cfg.cache.max_entries)?;
            Ok(out)
        })?,
    )?;

    let proj = ctx.project_dir.clone();
    t.set(
        "mail",
        lua.create_function(move |lua, ()| {
            let cfg = crate::config::AppConfig::load(&proj);
            let out = lua.create_table()?;
            out.set("driver", cfg.mail.driver)?;
            out.set("host", cfg.mail.host)?;
            out.set("port", cfg.mail.port)?;
            out.set("user", cfg.mail.user)?;
            out.set("from", cfg.mail.from)?;
            Ok(out)
        })?,
    )?;

    let proj = ctx.project_dir.clone();
    t.set(
        "storage",
        lua.create_function(move |lua, ()| {
            let cfg = crate::config::AppConfig::load(&proj);
            let out = lua.create_table()?;
            out.set("driver", cfg.storage.driver)?;
            out.set("root", cfg.storage.root)?;
            out.set("bucket", cfg.storage.bucket)?;
            out.set("region", cfg.storage.region)?;
            Ok(out)
        })?,
    )?;

    let proj = ctx.project_dir.clone();
    t.set(
        "log",
        lua.create_function(move |lua, ()| {
            let cfg = crate::config::AppConfig::load(&proj);
            let out = lua.create_table()?;
            out.set("level", cfg.log.level)?;
            out.set("format", cfg.log.format)?;
            Ok(out)
        })?,
    )?;

    let proj = ctx.project_dir.clone();
    t.set(
        "get",
        lua.create_function(move |lua, (key, default): (String, Option<Value>)| {
            let merged = crate::config::AppConfig::load_merged_toml(&proj);
            let mut cur: &toml::Value = &merged;
            for part in key.split('.') {
                match cur.get(part) {
                    Some(next) => cur = next,
                    None => return Ok(default.unwrap_or(Value::Nil)),
                }
            }
            let json_val = serde_json::to_value(cur)
                .map_err(|e| mlua::Error::RuntimeError(format!("ob:config: {e}")))?;
            lua.to_value(&json_val)
        })?,
    )?;

    let proj = ctx.project_dir.clone();
    t.set(
        "all",
        lua.create_function(move |lua, ()| {
            let merged = crate::config::AppConfig::load_merged_toml(&proj);
            let json_val = serde_json::to_value(merged)
                .map_err(|e| mlua::Error::RuntimeError(format!("ob:config: {e}")))?;
            lua.to_value(&json_val)
        })?,
    )?;

    Ok(t)
}

#[cfg(test)]
mod security_tests {
    use super::*;

    #[test]
    fn blocks_internal_and_metadata_addresses() {
        use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

        // Loopback
        assert!(is_blocked_fetch_ip(&IpAddr::V4(Ipv4Addr::LOCALHOST)));
        assert!(is_blocked_fetch_ip(&IpAddr::V6(Ipv6Addr::LOCALHOST)));
        // Private ranges
        assert!(is_blocked_fetch_ip(&"10.0.0.1".parse().unwrap()));
        assert!(is_blocked_fetch_ip(&"172.16.0.1".parse().unwrap()));
        assert!(is_blocked_fetch_ip(&"192.168.1.1".parse().unwrap()));
        // Link-local (the cloud metadata address)
        assert!(is_blocked_fetch_ip(&"169.254.169.254".parse().unwrap()));
        // Carrier-grade NAT
        assert!(is_blocked_fetch_ip(&"100.64.0.1".parse().unwrap()));
        // IPv6 unique local and link-local
        assert!(is_blocked_fetch_ip(&"fd00::1".parse().unwrap()));
        assert!(is_blocked_fetch_ip(&"fe80::1".parse().unwrap()));

        // A public address is allowed.
        assert!(!is_blocked_fetch_ip(&"93.184.216.34".parse().unwrap()));
        assert!(!is_blocked_fetch_ip(&"2606:2800:220:1::".parse().unwrap()));
    }

    #[test]
    fn escapes_strings_for_a_javascript_context() {
        assert_eq!(escape_js("</script>"), "\\u003c/script\\u003e");
        assert_eq!(escape_js("a\"b"), "a\\\"b");
        assert_eq!(escape_js("a'b"), "a\\'b");
        assert_eq!(escape_js("line\n"), "line\\n");
    }

    #[test]
    fn rejects_dangerous_url_schemes() {
        assert_eq!(escape_url("javascript:alert(1)"), "");
        assert_eq!(escape_url("data:text/html,<script>"), "");
        // A relative or http(s) URL survives, with the dangerous characters
        // percent-encoded.
        assert_eq!(escape_url("/dashboard"), "/dashboard");
        assert_eq!(
            escape_url("https://example.com/a b"),
            "https://example.com/a%20b"
        );
        assert_eq!(
            escape_url("https://example.com/?q=\"x\""),
            "https://example.com/?q=%22x%22"
        );
    }
}
