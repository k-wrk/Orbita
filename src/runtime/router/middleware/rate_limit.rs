use super::*;

pub(crate) fn register(lua: &Lua, t: &Table) -> LuaResult<()> {
    // Built-in Rate Limiting middleware (sliding window per IP)
    t.set(
        "rate_limit",
        lua.create_function(|lua, opts: Option<Table>| {
            let max_req = opts
                .as_ref()
                .and_then(|o| o.get::<usize>("max").ok())
                .unwrap_or(100);
            // `window` is the documented name; `window_secs` is kept as an
            // alias. Previously only `window_secs` was read, so the `window`
            // used by the scaffold and the guides was silently ignored.
            let window_secs = opts
                .as_ref()
                .and_then(|o| match o.get::<Value>("window") {
                    Ok(Value::Nil) | Err(_) => {
                        let legacy = o.get::<Value>("window_secs").ok()?;
                        if !matches!(legacy, Value::Nil) {
                            crate::deprecation::warn_known(
                                "router.rate_limit option `window_secs`",
                            );
                        }
                        Some(legacy)
                    }
                    Ok(v) => Some(v),
                })
                .and_then(|v| match v {
                    Value::Integer(n) if n > 0 => Some(n as u64),
                    Value::Number(n) if n > 0.0 => Some(n as u64),
                    Value::String(s) => match s.to_str() {
                        Ok(text) => crate::runtime::context::parse_duration_secs(&text).ok(),
                        Err(_) => None,
                    },
                    _ => None,
                })
                .unwrap_or(60);
            let path_prefix = opts
                .as_ref()
                .and_then(|o| o.get::<String>("path_prefix").ok());
            // Whether `X-Forwarded-For` may be used to identify the client.
            //
            // That header is supplied by the client, so trusting it without a
            // trusted proxy in front lets anyone forge a new identity per
            // request and bypass the limit entirely. It is only honoured when
            // the application explicitly says it sits behind a proxy.
            let trust_proxy = opts
                .as_ref()
                .and_then(|o| o.get::<bool>("trust_proxy").ok())
                .unwrap_or(false);

            let buckets: Arc<Mutex<HashMap<String, Vec<std::time::Instant>>>> =
                Arc::new(Mutex::new(HashMap::new()));

            lua.create_async_function(move |lua_owned, (ctx, next): (Table, Function)| {
                let path_prefix = path_prefix.clone();
                let buckets = buckets.clone();
                async move {
                    let lua = &lua_owned;
                    if let Some(ref prefix) = path_prefix {
                        let path = ctx.get::<String>("path").unwrap_or_default();
                        if !path.starts_with(prefix) {
                            return next.call_async::<Value>(()).await;
                        }
                    }

                    // The socket peer is the trustworthy identity; the forwarded
                    // header is only consulted when explicitly trusted.
                    let peer = ctx
                        .get::<String>("remote_addr")
                        .ok()
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "unknown".to_string());
                    let ip = if trust_proxy {
                        // Reverse proxies append the connecting client IP to the
                        // right of `X-Forwarded-For`; reading the rightmost entry
                        // prevents clients from spoofing arbitrary IPs on the left.
                        let headers = ctx.get::<Table>("headers").ok();
                        headers
                            .and_then(|h| h.get::<String>("x-forwarded-for").ok())
                            .and_then(|s| s.rsplit(',').next().map(|p| p.trim().to_string()))
                            .filter(|s| !s.is_empty())
                            .unwrap_or(peer)
                    } else {
                        peer
                    };

                    let now = std::time::Instant::now();
                    let window = std::time::Duration::from_secs(window_secs);
                    // The lock is released before the handler runs (and before any await).
                    let allowed = {
                        let mut map = buckets.lock().unwrap();

                        // Drop buckets that are past the window. Without this every
                        // distinct identity would stay in the map forever, and a
                        // forged `X-Forwarded-For` would grow it without limit.
                        map.retain(|_, hits| {
                            hits.retain(|t| now.duration_since(*t) < window);
                            !hits.is_empty()
                        });

                        let hits = map.entry(ip).or_default();
                        if hits.len() >= max_req {
                            false
                        } else {
                            hits.push(now);
                            true
                        }
                    };

                    if !allowed {
                        let resp = if crate::runtime::router::ctx_wants_problem(&ctx) {
                            let mut extras = serde_json::Map::new();
                            extras.insert("retry_after".into(), serde_json::json!(window_secs));
                            crate::runtime::router::build_problem_response(
                                lua,
                                &ctx,
                                429,
                                Some("Rate limit exceeded; retry after the Retry-After interval."),
                                Some("rate_limited"),
                                extras,
                            )?
                        } else {
                            build_text_response(
                                lua,
                                "429 Too Many Requests",
                                429,
                                "text/plain; charset=utf-8",
                            )?
                        };
                        if let Value::Table(ref tbl) = resp {
                            let hdrs = ensure_response_headers(lua, tbl)?;
                            hdrs.set("Retry-After", window_secs.to_string())?;
                        }
                        return Ok(resp);
                    }

                    next.call_async::<Value>(()).await
                }
            })
        })?,
    )?;
    Ok(())
}
