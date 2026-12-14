use super::*;

/// Default number of simultaneous connections the embedded server accepts.
pub(super) const DEFAULT_MAX_CONNECTIONS: usize = 512;

/// How long the server waits for a request body.
pub(super) const BODY_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// How long a request handler may run before the request is abandoned.
pub(super) const HANDLER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// Resolves when the process is asked to stop: `SIGINT` (Ctrl+C) and, on Unix, `SIGTERM`, which is
/// what systemd, Docker and Kubernetes send. Without `SIGTERM` a deploy would cut off the requests
/// in flight.
pub(super) async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

/// Asks every worker to stop (`SIGTERM`, so each drains its own requests), then waits for them for
/// a little longer than the drain takes, and only then kills the stragglers.
pub(super) async fn stop_workers(children: Vec<tokio::process::Child>) {
    let mut children = children;
    #[cfg(unix)]
    for child in &children {
        if let Some(pid) = child.id() {
            let _ = tokio::process::Command::new("kill")
                .args(["-TERM", &pid.to_string()])
                .status()
                .await;
        }
    }
    #[cfg(not(unix))]
    for child in &mut children {
        let _ = child.kill().await;
    }
    for child in &mut children {
        if tokio::time::timeout(std::time::Duration::from_secs(8), child.wait())
            .await
            .is_err()
        {
            let _ = child.kill().await;
        }
    }
}

pub(super) async fn bind_reuseport_listener(bind_addr: &str) -> std::io::Result<TcpListener> {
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

pub(super) async fn handle_hyper_request(
    lua: Lua,
    req: Request<Incoming>,
    handler: Function,
    max_body_size: usize,
    remote_ip: String,
    compress: bool,
    compress_min_bytes: usize,
) -> Response<RespBody> {
    let req_start = std::time::Instant::now();
    let log_method = req.method().as_str().to_string();
    let log_path = req.uri().path().to_string();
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
    crate::runtime::observability::access_log(
        &log_method,
        &log_path,
        resp.status().as_u16(),
        req_start.elapsed(),
        resp.headers()
            .get("x-request-id")
            .and_then(|v| v.to_str().ok()),
    );
    resp
}

fn is_production_env() -> bool {
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    crate::config::AppConfig::load(&cwd).is_prod()
}

fn server_error_response(is_prod: bool, detail: &str) -> Response<RespBody> {
    if is_prod {
        plain_error_response(500, "Internal Server Error")
    } else {
        plain_error_response(500, detail)
    }
}

pub(super) async fn handle_hyper_request_inner(
    lua: Lua,
    req: Request<Incoming>,
    handler: Function,
    max_body_size: usize,
    remote_ip: String,
    compress: bool,
    compress_min_bytes: usize,
) -> Response<RespBody> {
    let is_prod = is_production_env();
    let method = req.method().as_str().to_string();
    let path = req.uri().path().to_string();
    let query_str = req.uri().query().unwrap_or("").to_string();

    let mut accepts_gzip = false;
    let headers_tbl = match lua.create_table_with_capacity(0, req.headers().len()) {
        Ok(t) => t,
        Err(e) => return server_error_response(is_prod, &e.to_string()),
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
        // In HTTP/2, browsers frequently split `Cookie` across multiple header
        // frames (RFC 9113 §8.2.3). Preserve all values instead of overwriting.
        if key == "cookie" {
            if let Ok(Some(prev)) = headers_tbl.raw_get::<Option<String>>(key) {
                let _ = headers_tbl.raw_set(key, format!("{prev}; {val}"));
                continue;
            }
        } else if key == "x-forwarded-for"
            && let Ok(Some(prev)) = headers_tbl.raw_get::<Option<String>>(key)
        {
            let _ = headers_tbl.raw_set(key, format!("{prev}, {val}"));
            continue;
        }
        let _ = headers_tbl.raw_set(key, val);
    }

    // Reads the binary body with a size limit (protection against DoS / OOM, binary uploads stay intact)
    //
    // A byte limit does not stop a *trickle*: the client sends the headers
    // quickly and then drips the body slowly, holding the connection
    // indefinitely. A read deadline closes that window.
    let api_client = {
        let header = |name: &str| headers_tbl.raw_get::<Option<String>>(name).ok().flatten();
        crate::runtime::problem::wants_problem(
            &path,
            header("accept").as_deref(),
            header("content-type").as_deref(),
        )
    };
    let limited_body = Limited::new(req.into_body(), max_body_size);
    let body_bytes = match tokio::time::timeout(BODY_READ_TIMEOUT, limited_body.collect()).await {
        Ok(Ok(collected)) => collected.to_bytes(),
        Ok(Err(_)) => {
            return request_error_response(413, "Payload Too Large", api_client, &path);
        }
        Err(_) => return request_error_response(408, "Request Timeout", api_client, &path),
    };
    let body_lua = if body_bytes.is_empty() {
        match lua.create_string("") {
            Ok(s) => s,
            Err(e) => return server_error_response(is_prod, &e.to_string()),
        }
    } else {
        match lua.create_string(&body_bytes) {
            Ok(s) => s,
            Err(e) => return server_error_response(is_prod, &e.to_string()),
        }
    };

    let query_tbl = match lua.create_table() {
        Ok(t) => t,
        Err(e) => return server_error_response(is_prod, &e.to_string()),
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
        Err(e) => return server_error_response(is_prod, &e.to_string()),
    };
    let _ = req_tbl.raw_set("method", method);
    let _ = req_tbl.raw_set("path", path);
    let _ = req_tbl.raw_set("remote_addr", remote_ip);
    let _ = req_tbl.raw_set("query_string", query_str);
    let _ = req_tbl.raw_set("query", query_tbl);
    let _ = req_tbl.raw_set("headers", headers_tbl);
    let _ = req_tbl.raw_set("body", body_lua);

    // A hung handler consumes the connection and the task indefinitely.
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
            return server_error_response(is_prod, &format!("Internal Server Error: {e}"));
        }
    };

    if let Some(sse_resp) = try_build_sse_stream_response(&lua, &res_val) {
        return sse_resp;
    }

    let (status, content_type, extra_headers, mut resp_body) = match extract_http_response(res_val)
    {
        Ok(tuple) => tuple,
        Err(e) => {
            eprintln!("HTTP response error: {e}");
            return server_error_response(is_prod, &format!("Response error: {e}"));
        }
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
        .body(full_body(resp_body))
        .unwrap_or_else(|_| plain_error_response(500, "Failed to build HTTP response"))
}

pub(super) fn is_compressible_mime(ct: &str) -> bool {
    let lower = ct.to_ascii_lowercase();
    if lower.starts_with("text/event-stream") {
        return false;
    }
    lower.starts_with("text/")
        || lower.contains("application/json")
        || lower.contains("application/javascript")
        || lower.contains("image/svg+xml")
        || lower.contains("application/xml")
}

pub(super) fn plain_error_response(status: u16, msg: &str) -> Response<RespBody> {
    Response::builder()
        .status(StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR))
        .header(hyper::header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(full_body(msg.to_string()))
        .unwrap()
}

/// An error found while reading the request, before any route runs: a problem+json document for
/// API clients, plain text otherwise.
fn request_error_response(
    status: u16,
    text: &str,
    api_client: bool,
    path: &str,
) -> Response<RespBody> {
    if !api_client {
        return plain_error_response(status, text);
    }
    let doc = crate::runtime::problem::body(status, None, Some(path), None, serde_json::Map::new());
    Response::builder()
        .status(StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR))
        .header(
            hyper::header::CONTENT_TYPE,
            crate::runtime::problem::CONTENT_TYPE,
        )
        .body(full_body(doc.to_string()))
        .unwrap()
}

pub(super) fn prepend_doctype_if_html(html: String) -> String {
    let trimmed = html.trim_start();
    if trimmed
        .get(..5)
        .is_some_and(|p| p.eq_ignore_ascii_case("<html"))
    {
        format!("<!DOCTYPE html>{html}")
    } else {
        html
    }
}

pub(super) fn extract_http_response(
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
            // If it directly returned a VNode from .luax / ob:html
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
                            // Support for multiple headers with the same name (e.g. Set-Cookie)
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

pub(super) fn register(lua: &Lua, ctx: &RuntimeContext, t: &Table) -> LuaResult<()> {
    // http.serve(handler) ou http.serve(opts, handler)
    let perms = ctx.permissions.clone();
    let project_dir = ctx.project_dir.clone();
    t.set(
        "serve",
        lua.create_async_function(move |lua, (first, second): (Value, Option<Function>)| {
            let perms = perms.clone();
            let project_dir = project_dir.clone();
            async move {
                // `ob routes` runs the entry point only to collect the routing table.
                if crate::runtime::router::dump_mode() {
                    return Ok(());
                }
                let app_cfg = crate::config::AppConfig::load(&project_dir);
                crate::runtime::observability::init_access_log(&project_dir);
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
                let (tls_acceptor, acme_dir) =
                    crate::runtime::stdlib::http::tls::resolve_server_tls_and_acme(
                        &opts,
                        &app_cfg.server,
                        &project_dir,
                    )?;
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
                    shutdown_signal().await;
                    println!("\nShutting down {workers} Orbita workers...");
                    stop_workers(children).await;
                    return Ok(());
                }

                let listener = bind_reuseport_listener(&bind_addr).await.map_err(|e| {
                    mlua::Error::RuntimeError(format!("http.serve bind '{bind_addr}': {e}"))
                })?;

                let local_addr = listener
                    .local_addr()
                    .map(|a| a.to_string())
                    .unwrap_or_else(|_| bind_addr.clone());
                let scheme = if tls_acceptor.is_some() { "https" } else { "http" };
                if let Ok(wid) = std::env::var("ORBITA_WORKER_ID") {
                    println!("Orbita worker #{wid} listening on {scheme}://{local_addr}");
                } else {
                    println!("Orbita HTTP server listening on {scheme}://{local_addr}");
                }

                let graceful = GracefulShutdown::new();
                let served = Arc::new(AtomicUsize::new(0));
                // Limit on simultaneous connections: each one occupies a task.
                let max_connections = std::env::var("ORBITA_MAX_CONNECTIONS")
                    .ok()
                    .and_then(|v| v.trim().parse::<usize>().ok())
                    .filter(|n| *n > 0)
                    .unwrap_or(DEFAULT_MAX_CONNECTIONS);
                let conn_semaphore = Arc::new(tokio::sync::Semaphore::new(max_connections));
                let mut stop = std::pin::pin!(shutdown_signal());

                loop {
                    let accept_res = tokio::select! {
                        res = listener.accept() => res,
                        _ = &mut stop => {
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

                    let lua_conn = lua.clone();
                    let handler_conn = handler.clone();
                    let ws_conn = ws_handler.clone();
                    let served_conn = served.clone();
                    let remote_ip = peer_addr.ip().to_string();
                    let acme_conn = acme_dir.clone();

                    let service = service_fn(move |req: Request<Incoming>| {
                        let lua_req = lua_conn.clone();
                        let handler_req = handler_conn.clone();
                        let ws_req = ws_conn.clone();
                        let served_req = served_conn.clone();
                        let ip = remote_ip.clone();
                        let acme_req = acme_conn.clone();
                        async move {
                            served_req.fetch_add(1, Ordering::Relaxed);
                            if let Some(ref dir) = acme_req
                                && let Some(tok) =
                                    crate::runtime::stdlib::http::tls::resolve_acme_challenge(
                                        dir,
                                        req.uri().path(),
                                    )
                            {
                                return Ok::<_, std::convert::Infallible>(plain_error_response(
                                    200,
                                    &tok,
                                ));
                            }
                            if let Some(ws_fn) = ws_req
                                && hyper_tungstenite::is_upgrade_request(&req) {
                                    return Ok::<_, std::convert::Infallible>(
                                        handle_ws_upgrade(lua_req, req, ws_fn, ip),
                                    );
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

                    let conn_permit = tokio::select! {
                        permit = conn_semaphore.clone().acquire_owned() => permit.ok(),
                        _ = &mut stop => {
                            println!("\nOrbita HTTP server shutting down gracefully...");
                            break;
                        }
                    };
                    let handle = if let Some(ref acceptor) = tls_acceptor {
                        let acceptor = acceptor.clone();
                        tokio::spawn(async move {
                            let _permit = conn_permit;
                            crate::runtime::stdlib::http::tls::serve_tls_connection(
                                acceptor, stream, service,
                            )
                            .await;
                        })
                    } else {
                        let mut builder = AutoServerBuilder::new(TokioExecutor::new());
                        builder
                            .http1()
                            .timer(hyper_util::rt::TokioTimer::new())
                            .header_read_timeout(Duration::from_secs(15));
                        builder.http2().max_concurrent_streams(100);
                        let watched = graceful.watch(
                            builder
                                .serve_connection_with_upgrades(TokioIo::new(stream), service)
                                .into_owned(),
                        );
                        tokio::spawn(async move {
                            let _permit = conn_permit;
                            if let Err(e) = watched.await
                                && !e
                                    .to_string()
                                    .contains("connection closed before message completed")
                            {
                                eprintln!("HTTP connection error: {e}");
                            }
                        })
                    };

                    if let Some(limit) = max_requests {
                        let _ = handle.await;
                        if served.load(Ordering::Relaxed) >= limit {
                            break;
                        }
                    }
                }

                // Drains in-flight connections for up to 5 seconds on shutdown; a second Ctrl+C
                // stops waiting.
                tokio::select! {
                    _ = tokio::time::timeout(Duration::from_secs(5), graceful.shutdown()) => {}
                    _ = tokio::signal::ctrl_c() => {}
                }
                Ok(())
            }
        })?,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compressible_mime_types() {
        for ct in [
            "text/html",
            "TEXT/CSS",
            "application/json; charset=utf-8",
            "image/svg+xml",
        ] {
            assert!(is_compressible_mime(ct), "{ct}");
        }
        for ct in ["image/png", "application/octet-stream", "video/mp4"] {
            assert!(!is_compressible_mime(ct), "{ct}");
        }
    }

    #[test]
    fn doctype_is_added_only_to_html_documents() {
        assert_eq!(
            prepend_doctype_if_html("  <html><body></body></html>".into()),
            "<!DOCTYPE html>  <html><body></body></html>"
        );
        assert_eq!(prepend_doctype_if_html("<p>x</p>".into()), "<p>x</p>");
        assert_eq!(prepend_doctype_if_html("<ht".into()), "<ht");
    }

    #[test]
    fn plain_error_response_sets_status_and_type() {
        let r = plain_error_response(413, "too big");
        assert_eq!(r.status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(
            r.headers().get(hyper::header::CONTENT_TYPE).unwrap(),
            "text/plain; charset=utf-8"
        );
        // An invalid status falls back to 500 instead of panicking.
        assert_eq!(
            plain_error_response(99, "x").status(),
            StatusCode::INTERNAL_SERVER_ERROR
        );
    }

    #[test]
    fn extract_response_from_strings_and_tables() {
        let lua = Lua::new();
        let (s, ct, _, body) =
            extract_http_response(Value::String(lua.create_string("<b>hi</b>").unwrap())).unwrap();
        assert_eq!(
            (s, ct.as_str(), body.as_slice()),
            (200, "text/html; charset=utf-8", &b"<b>hi</b>"[..])
        );
        let (_, ct, _, _) =
            extract_http_response(Value::String(lua.create_string("plain").unwrap())).unwrap();
        assert_eq!(ct, "text/plain; charset=utf-8");

        let t: Table = lua
            .load(r#"return { status = 201, headers = { ["X-A"] = "1" }, body = "made" }"#)
            .eval()
            .unwrap();
        let (status, _, headers, body) = extract_http_response(Value::Table(t)).unwrap();
        assert_eq!(status, 201);
        assert_eq!(body, b"made");
        assert!(
            headers
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("x-a") && v == "1")
        );
    }

    #[test]
    fn request_errors_are_problem_json_for_api_clients_and_plain_text_otherwise() {
        let api = request_error_response(413, "Payload Too Large", true, "/api/upload");
        assert_eq!(api.status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(
            api.headers().get(hyper::header::CONTENT_TYPE).unwrap(),
            "application/problem+json; charset=utf-8"
        );
        let plain = request_error_response(408, "Request Timeout", false, "/page");
        assert_eq!(
            plain.headers().get(hyper::header::CONTENT_TYPE).unwrap(),
            "text/plain; charset=utf-8"
        );
    }
}
