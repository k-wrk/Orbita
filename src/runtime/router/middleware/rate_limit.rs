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
            let store = opts
                .as_ref()
                .and_then(|o| o.get::<String>("store").ok())
                .unwrap_or_else(|| "memory".to_string())
                .to_ascii_lowercase();
            if store != "memory" && store != "redis" {
                return Err(mlua::Error::RuntimeError(format!(
                    "router.rate_limit: unknown store '{store}' (expected 'memory' or 'redis')"
                )));
            }
            let on_error = opts
                .as_ref()
                .and_then(|o| o.get::<String>("on_error").ok())
                .unwrap_or_else(|| "allow".to_string())
                .to_ascii_lowercase();
            if on_error != "allow" && on_error != "deny" {
                return Err(mlua::Error::RuntimeError(format!(
                    "router.rate_limit: unknown on_error '{on_error}' (expected 'allow' or 'deny')"
                )));
            }
            let redis_url = opts
                .as_ref()
                .and_then(|o| o.get::<String>("redis_url").ok())
                .filter(|s| !s.is_empty())
                .or_else(|| std::env::var("REDIS_URL").ok().filter(|s| !s.is_empty()))
                .unwrap_or_else(|| {
                    let cwd = std::env::current_dir().unwrap_or_default();
                    crate::config::AppConfig::load(&cwd).cache.url
                });
            let prefix = opts
                .as_ref()
                .and_then(|o| o.get::<String>("prefix").ok())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "orbita:rl:".to_string());

            #[cfg(not(feature = "redis"))]
            if store == "redis" {
                return Err(mlua::Error::RuntimeError(
                    "router.rate_limit: store='redis' requires the 'redis' feature (rebuild with --features redis)"
                        .into(),
                ));
            }
            let buckets: Arc<Mutex<HashMap<String, Vec<std::time::Instant>>>> =
                Arc::new(Mutex::new(HashMap::new()));
            #[cfg(feature = "redis")]
            let redis_client: Option<Arc<redis::Client>> = if store == "redis" {
                redis::Client::open(redis_url.as_str()).ok().map(Arc::new)
            } else {
                None
            };
            #[cfg(not(feature = "redis"))]
            let _ = (&redis_url, &on_error, &prefix);

            lua.create_async_function(move |lua_owned, (ctx, next): (Table, Function)| {
                let path_prefix = path_prefix.clone();
                let buckets = buckets.clone();
                #[cfg(feature = "redis")]
                let store = store.clone();
                #[cfg(feature = "redis")]
                let on_error = on_error.clone();
                #[cfg(feature = "redis")]
                let prefix = prefix.clone();
                #[cfg(feature = "redis")]
                let redis_client = redis_client.clone();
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

                    let allowed = {
                        #[cfg(feature = "redis")]
                        let redis_res: Option<bool> = if store == "redis" {
                            let key = format!("{prefix}{ip}");
                            let fail_allow = on_error == "allow";
                            Some(match redis_client {
                                Some(client) => {
                                    let res =
                                        tokio::task::spawn_blocking(move || -> Result<bool, String> {
                                            let mut conn = client
                                                .get_connection_with_timeout(
                                                    std::time::Duration::from_secs(2),
                                                )
                                                .map_err(|e| e.to_string())?;
                                            let count: i64 = redis::Script::new(
                                                "local c = redis.call('INCR', KEYS[1]); \
                                                 if c == 1 then redis.call('EXPIRE', KEYS[1], ARGV[1]) end; \
                                                 return c",
                                            )
                                            .key(&key)
                                            .arg(window_secs as i64)
                                            .invoke(&mut conn)
                                            .map_err(|e| e.to_string())?;
                                            Ok((count as usize) <= max_req)
                                        })
                                        .await;
                                    match res {
                                        Ok(Ok(ok)) => ok,
                                        _ => fail_allow,
                                    }
                                }
                                None => fail_allow,
                            })
                        } else {
                            None
                        };
                        #[cfg(not(feature = "redis"))]
                        let redis_res: Option<bool> = None;

                        if let Some(ok) = redis_res {
                            ok
                        } else {
                            let now = std::time::Instant::now();
                            let window = std::time::Duration::from_secs(window_secs);
                            let mut map = buckets.lock().unwrap();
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

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crate::permissions::Permissions;
    use crate::runtime::OrbRuntime;

    #[tokio::test]
    async fn redis_rate_limit_honours_on_error_allow_and_deny() {
        let rt =
            OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new()).unwrap();
        rt.eval_source(
            r#"
            local router = require("ob:router")
            local allow_app = router.new()
                :use(router.rate_limit({
                    max = 1,
                    window = 60,
                    store = "redis",
                    redis_url = "redis://127.0.0.1:1/",
                    on_error = "allow",
                }))
                :get("/x", function(ctx) return ctx:text("ok") end)
            assert(allow_app:handler()({ method = "GET", path = "/x", headers = {}, query = {} }).status == 200)

            local deny_app = router.new()
                :use(router.rate_limit({
                    max = 1,
                    window = 60,
                    store = "redis",
                    redis_url = "redis://127.0.0.1:1/",
                    on_error = "deny",
                }))
                :get("/x", function(ctx) return ctx:text("ok") end)
            assert(deny_app:handler()({ method = "GET", path = "/x", headers = {}, query = {} }).status == 429)

            local ok = pcall(router.rate_limit, { store = "invalid" })
            assert(not ok, "invalid store should error")
            local ok2 = pcall(router.rate_limit, { store = "redis", on_error = "bogus" })
            assert(not ok2, "invalid on_error should error")
        "#,
            "@rl_redis_failmode",
        )
        .await
        .unwrap();
    }
}
