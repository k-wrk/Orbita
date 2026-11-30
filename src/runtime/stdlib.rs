use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use mlua::{
    Function, Lua, LuaSerdeExt, MultiValue, Result as LuaResult, Table, UserData, UserDataMethods,
    Value,
};
use rusqlite::{Connection, types::Value as SqlValue};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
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
pub fn load_builtin_module(lua: &Lua, name: &str, ctx: &RuntimeContext) -> LuaResult<Option<Table>> {
    let module = match name {
        "ob:fs" => build_fs_module(lua, ctx.clone())?,
        "ob:json" => build_json_module(lua)?,
        "ob:env" => build_env_module(lua, ctx.clone())?,
        "ob:http" => build_http_module(lua, ctx.clone())?,
        "ob:router" => crate::runtime::router::build_router_module(lua, ctx.clone())?,
        "ob:sqlite" => build_sqlite_module(lua, ctx.clone())?,
        "ob:db" => crate::runtime::db::build_db_module(lua, ctx.clone())?,
        "ob:embed" => build_embed_module(lua, ctx.clone())?,
        "ob:html" => build_html_module(lua, ctx.clone())?,
        "ob:crypto" => build_crypto_module(lua)?,
        "ob:path" => build_path_module(lua)?,
        "ob:process" => build_process_module(lua, ctx.clone())?,
        "ob:config" => build_config_module(lua, ctx.clone())?,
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
        lua.create_function(|lua, val: Value| {
            let json_val: serde_json::Value = lua.from_value(val)?;
            serde_json::to_string(&json_val)
                .map_err(|e| mlua::Error::RuntimeError(format!("json.encode: {e}")))
        })?,
    )?;

    t.set(
        "encode_pretty",
        lua.create_function(|lua, val: Value| {
            let json_val: serde_json::Value = lua.from_value(val)?;
            serde_json::to_string_pretty(&json_val)
                .map_err(|e| mlua::Error::RuntimeError(format!("json.encode_pretty: {e}")))
        })?,
    )?;

    t.set(
        "decode",
        lua.create_function(|lua, raw: String| {
            let json_val: serde_json::Value = serde_json::from_str(&raw)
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
    t.set(
        "get",
        lua.create_function(move |_, key: String| {
            perms
                .check_env(&key)
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            Ok(std::env::var(&key).ok())
        })?,
    )?;

    let perms = ctx.permissions.clone();
    t.set(
        "all",
        lua.create_function(move |lua, ()| {
            perms
                .check_env("*")
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            let map = lua.create_table()?;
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

                let client = reqwest::Client::builder()
                    .user_agent(concat!("ob/", env!("CARGO_PKG_VERSION")))
                    .build()
                    .map_err(|e| mlua::Error::RuntimeError(format!("http.fetch: {e}")))?;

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
                let body_text = resp
                    .text()
                    .await
                    .map_err(|e| mlua::Error::RuntimeError(format!("http.fetch body: {e}")))?;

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

                let (host, port, max_requests) = match opts {
                    Value::Integer(p) => (app_cfg.server.host, p as u16, None),
                    Value::Number(p) => (app_cfg.server.host, p as u16, None),
                    Value::Table(tbl) => {
                        let h = tbl
                            .get::<String>("host")
                            .unwrap_or_else(|_| app_cfg.server.host.clone());
                        let p = tbl.get::<u16>("port").unwrap_or(app_cfg.server.port);
                        let max = tbl.get::<usize>("max_requests").ok();
                        (h, p, max)
                    }
                    _ => (app_cfg.server.host, app_cfg.server.port, None),
                };

                let bind_addr = format!("{host}:{port}");
                perms
                    .check_net(&bind_addr)
                    .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;

                let listener = TcpListener::bind(&bind_addr).await.map_err(|e| {
                    mlua::Error::RuntimeError(format!("http.serve bind '{bind_addr}': {e}"))
                })?;

                let local_addr = listener
                    .local_addr()
                    .map(|a| a.to_string())
                    .unwrap_or_else(|_| bind_addr.clone());
                println!("Orbita HTTP server listening on http://{local_addr}");

                let mut served = 0usize;
                loop {
                    let (stream, _) = listener.accept().await.map_err(|e| {
                        mlua::Error::RuntimeError(format!("http.serve accept: {e}"))
                    })?;

                    let lua_conn = lua.clone();
                    let handler_conn = handler.clone();
                    let task = tokio::spawn(async move {
                        if let Err(e) = handle_http_connection(lua_conn, stream, handler_conn).await {
                            eprintln!("HTTP request error: {e}");
                        }
                    });

                    served += 1;
                    if let Some(limit) = max_requests {
                        let _ = task.await;
                        if served >= limit {
                            break;
                        }
                    }
                }

                Ok(())
            }
        })?,
    )?;

    Ok(t)
}

async fn handle_http_connection(
    lua: Lua,
    stream: tokio::net::TcpStream,
    handler: Function,
) -> LuaResult<()> {
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);

    let mut request_line = String::new();
    let n = reader
        .read_line(&mut request_line)
        .await
        .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
    if n == 0 {
        return Ok(());
    }

    let mut parts = request_line.trim().split_whitespace();
    let method = parts.next().unwrap_or("GET").to_string();
    let raw_target = parts.next().unwrap_or("/");
    let (path, query_str) = match raw_target.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (raw_target.to_string(), String::new()),
    };

    let headers_tbl = lua.create_table()?;
    let mut content_length = 0usize;
    loop {
        let mut line = String::new();
        let read = reader
            .read_line(&mut line)
            .await
            .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
        if read == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_string();
            if key == "content-length" {
                content_length = val.parse().unwrap_or(0);
            }
            headers_tbl.set(key, val)?;
        }
    }

    let mut body_bytes = vec![0u8; content_length];
    if content_length > 0 {
        reader
            .read_exact(&mut body_bytes)
            .await
            .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
    }
    let body = String::from_utf8_lossy(&body_bytes).to_string();

    let query_tbl = lua.create_table()?;
    if !query_str.is_empty() {
        for pair in query_str.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                query_tbl.set(k, v)?;
            } else if !pair.is_empty() {
                query_tbl.set(pair, "")?;
            }
        }
    }

    let req_tbl = lua.create_table()?;
    req_tbl.set("method", method)?;
    req_tbl.set("path", path)?;
    req_tbl.set("query_string", query_str)?;
    req_tbl.set("query", query_tbl)?;
    req_tbl.set("headers", headers_tbl)?;
    req_tbl.set("body", body)?;

    let res_val = handler.call_async::<Value>(req_tbl).await?;
    let (status, content_type, extra_headers, resp_body) = extract_http_response(res_val)?;

    let status_text = match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        422 => "Unprocessable Entity",
        500 => "Internal Server Error",
        _ => "OK",
    };

    let mut head = format!(
        "HTTP/1.1 {status} {status_text}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n",
        resp_body.len()
    );
    for (k, v) in extra_headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");

    write_half
        .write_all(head.as_bytes())
        .await
        .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
    if !resp_body.is_empty() {
        write_half
            .write_all(&resp_body)
            .await
            .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
    }
    write_half
        .flush()
        .await
        .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;

    Ok(())
}

fn prepend_doctype_if_html(html: String) -> String {
    let trimmed = html.trim_start();
    if trimmed.len() >= 5 && trimmed[..5].eq_ignore_ascii_case("<html") {
        format!("<!DOCTYPE html>{html}")
    } else {
        html
    }
}

fn extract_http_response(
    val: Value,
) -> LuaResult<(u16, String, Vec<(String, String)>, Vec<u8>)> {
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
        Value::Nil => Ok((204, "text/plain; charset=utf-8".to_string(), Vec::new(), Vec::new())),
        other => Ok((
            200,
            "text/plain; charset=utf-8".to_string(),
            Vec::new(),
            format!("{other:?}").into_bytes(),
        )),
    }
}

// ============================================================================
// orb:sqlite (rusqlite bundled)
// ============================================================================

struct SqliteDb {
    conn: Arc<Mutex<Option<Connection>>>,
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
            let changed = conn
                .execute(&sql, rusqlite::params_from_iter(sql_params.iter()))
                .map_err(|e| mlua::Error::RuntimeError(format!("sqlite.exec: {e}")))?;
            Ok(changed)
        });

        methods.add_method("query", |lua, this, (sql, params): (String, Option<Table>)| {
            let guard = this
                .conn
                .lock()
                .map_err(|_| mlua::Error::RuntimeError("sqlite lock poisoned".to_string()))?;
            let conn = guard
                .as_ref()
                .ok_or_else(|| mlua::Error::RuntimeError("conexão sqlite fechada".to_string()))?;

            let sql_params = lua_table_to_sql_params(params)?;
            let mut stmt = conn
                .prepare(&sql)
                .map_err(|e| mlua::Error::RuntimeError(format!("sqlite.query prepare: {e}")))?;

            let col_names: Vec<String> = stmt
                .column_names()
                .iter()
                .map(|s| (*s).to_string())
                .collect();

            let mut rows = stmt
                .query(rusqlite::params_from_iter(sql_params.iter()))
                .map_err(|e| mlua::Error::RuntimeError(format!("sqlite.query: {e}")))?;

            let result = lua.create_table()?;
            let mut row_idx = 1usize;

            while let Some(row) = rows
                .next()
                .map_err(|e| mlua::Error::RuntimeError(format!("sqlite.query row: {e}")))?
            {
                let row_tbl = lua.create_table()?;
                for (i, col_name) in col_names.iter().enumerate() {
                    let val = row
                        .get_ref(i)
                        .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                    let lua_val = match val {
                        rusqlite::types::ValueRef::Null => Value::Nil,
                        rusqlite::types::ValueRef::Integer(n) => Value::Integer(n as i32),
                        rusqlite::types::ValueRef::Real(f) => Value::Number(f),
                        rusqlite::types::ValueRef::Text(bytes) => {
                            Value::String(lua.create_string(bytes)?)
                        }
                        rusqlite::types::ValueRef::Blob(bytes) => {
                            Value::String(lua.create_string(bytes)?)
                        }
                    };
                    row_tbl.set(col_name.as_str(), lua_val)?;
                }
                result.set(row_idx, row_tbl)?;
                row_idx += 1;
            }

            Ok(result)
        });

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

            Ok(SqliteDb {
                conn: Arc::new(Mutex::new(Some(conn))),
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
            std::fs::read_to_string(&full).map_err(|e| {
                mlua::Error::RuntimeError(format!("embed.read('{rel_path}'): {e}"))
            })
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
    t.set(
        "render_template",
        lua.create_function(|lua, (raw_tpl, data): (String, Option<Table>)| {
            render_html_template(lua, &raw_tpl, data, "@inline_template")
        })?,
    )?;

    let embedded = ctx.embedded_files.clone();
    let project_dir = ctx.project_dir.clone();
    t.set(
        "template",
        lua.create_function(move |lua, (rel_path, data): (String, Option<Table>)| {
            let norm = rel_path.trim_start_matches("./").replace('\\', "/");
            let tpl_src = if let Some(ref map) = embedded {
                let candidates = [
                    norm.clone(),
                    format!("src/{norm}"),
                    format!("__embed__/{norm}"),
                ];
                let mut found = None;
                for c in &candidates {
                    if let Some(bytes) = map.get(c) {
                        found = Some(String::from_utf8_lossy(bytes).to_string());
                        break;
                    }
                }
                found.ok_or_else(|| {
                    mlua::Error::RuntimeError(format!("html.template('{rel_path}') not found in bundle"))
                })?
            } else {
                let p1 = project_dir.join(&norm);
                let p2 = project_dir.join("src").join(&norm);
                let target = if p1.is_file() { p1 } else { p2 };
                std::fs::read_to_string(&target).map_err(|e| {
                    mlua::Error::RuntimeError(format!("html.template('{rel_path}'): {e}"))
                })?
            };
            render_html_template(lua, &tpl_src, data, &format!("@{norm}"))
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
                    let encoded = serde_json::to_string(&json_val)
                        .map_err(|e| mlua::Error::RuntimeError(format!("html.island props: {e}")))?;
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
    lua.create_function(|lua, (tag, props, children): (Value, Option<Table>, Option<Table>)| {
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
    })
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

pub fn render_html_template(
    lua: &Lua,
    template_src: &str,
    data: Option<Table>,
    chunk_name: &str,
) -> LuaResult<String> {
    let compiled = crate::template::compile_template(template_src)
        .map_err(|e| mlua::Error::RuntimeError(format!("template '{chunk_name}': {e}")))?;

    let env = lua.create_table()?;
    let mt = lua.create_table()?;
    mt.set("__index", lua.globals())?;
    env.set_metatable(Some(mt));

    if let Some(d) = data {
        for pair in d.pairs::<Value, Value>() {
            let (k, v) = pair?;
            env.set(k, v)?;
        }
    }

    env.set(
        "__escape",
        lua.create_function(|_, val: Value| match val {
            Value::Nil => Ok(String::new()),
            Value::Boolean(b) => Ok(b.to_string()),
            Value::Integer(n) => Ok(n.to_string()),
            Value::Number(f) => Ok(f.to_string()),
            Value::String(s) => Ok(escape_html(&s.to_str()?)),
            other => Ok(escape_html(&format!("{other:?}"))),
        })?,
    )?;

    env.set(
        "__attr",
        lua.create_function(|_, (name, val): (String, Value)| match val {
            Value::Nil | Value::Boolean(false) => Ok(String::new()),
            Value::Boolean(true) => Ok(format!(" {name}")),
            Value::Integer(n) => Ok(format!(" {name}=\"{n}\"")),
            Value::Number(f) => Ok(format!(" {name}=\"{f}\"")),
            Value::String(s) => Ok(format!(" {name}=\"{}\"", escape_html(&s.to_str()?))),
            other => Ok(format!(" {name}=\"{}\"", escape_html(&format!("{other:?}")))),
        })?,
    )?;

    env.set(
        "__render_comp",
        lua.create_function(|_, (comp, props): (Value, Table)| match comp {
            Value::Function(func) => {
                let res = func.call::<Value>(props)?;
                match res {
                    Value::String(s) => Ok(s.to_str()?.to_string()),
                    other => render_vnode(&other),
                }
            }
            other => Err(mlua::Error::RuntimeError(format!(
                "template component is not callable: {other:?}"
            ))),
        })?,
    )?;

    lua.load(&compiled)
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
        lua.create_function(|_, data: String| {
            let mut hasher = Sha256::new();
            hasher.update(data.as_bytes());
            Ok(hex::encode(hasher.finalize()))
        })?,
    )?;

    t.set(
        "hex_encode",
        lua.create_function(|_, data: String| Ok(hex::encode(data.as_bytes())))?,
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
            let salt = generate_random_bytes(16);
            let rounds: u32 = 100_000;
            let digest = derive_password_hash(password.as_bytes(), &salt, rounds);
            Ok(format!(
                "ob_sha256${rounds}${}${}",
                hex::encode(&salt),
                hex::encode(&digest)
            ))
        })?,
    )?;

    t.set(
        "verify_password",
        lua.create_function(|_, (password, stored): (String, String)| {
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
                    .map_err(|e| mlua::Error::RuntimeError(format!("process.exec('{cmd}'): {e}")))?;

                let res = lua.create_table()?;
                res.set("code", output.status.code().unwrap_or(1))?;
                res.set("ok", output.status.success())?;
                res.set("stdout", String::from_utf8_lossy(&output.stdout).to_string())?;
                res.set("stderr", String::from_utf8_lossy(&output.stderr).to_string())?;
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
        "server",
        lua.create_function(move |lua, ()| {
            let cfg = crate::config::AppConfig::load(&proj);
            let out = lua.create_table()?;
            out.set("host", cfg.server.host)?;
            out.set("port", cfg.server.port)?;
            Ok(out)
        })?,
    )?;

    let proj2 = ctx.project_dir.clone();
    t.set(
        "database",
        lua.create_function(move |lua, ()| {
            let cfg = crate::config::AppConfig::load(&proj2);
            let out = lua.create_table()?;
            out.set("path", cfg.database.path)?;
            Ok(out)
        })?,
    )?;

    let proj3 = ctx.project_dir.clone();
    t.set(
        "all",
        lua.create_function(move |lua, ()| {
            let raw = crate::config::AppConfig::load_raw_toml(&proj3).unwrap_or_default();
            let val: toml::Value = toml::from_str(&raw)
                .unwrap_or_else(|_| toml::Value::Table(toml::map::Map::new()));
            let json_val = serde_json::to_value(val)
                .map_err(|e| mlua::Error::RuntimeError(format!("ob:config: {e}")))?;
            lua.to_value(&json_val)
        })?,
    )?;

    Ok(t)
}
