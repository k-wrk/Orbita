use super::*;

pub fn build_router_module(lua: &Lua, ctx: RuntimeContext) -> LuaResult<Table> {
    let t = lua.create_table()?;

    let ctx_new = ctx.clone();
    t.set(
        "new",
        lua.create_function(move |lua, opts: Option<Table>| {
            let router = OrbRouter::new(ctx_new.clone());
            if let Some(tbl) = opts {
                if let Ok(routes_dir) = tbl.get::<String>("routes_dir") {
                    router.mount_directory("/", &routes_dir)?;
                }
                if let Ok(static_dir) = tbl.get::<String>("static_dir") {
                    let prefix = tbl
                        .get::<String>("static_prefix")
                        .unwrap_or_else(|_| "/assets".to_string());
                    crate::runtime::cache::register_static_mount(&prefix, &static_dir);
                    let mut st = router
                        .state
                        .write()
                        .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;
                    st.statics.push(StaticMount {
                        prefix,
                        dir: static_dir,
                    });
                }
            }
            lua.create_userdata(router)
        })?,
    )?;

    t.set(
        "html",
        lua.create_function(|lua, (val, status): (Value, Option<u16>)| {
            build_html_response(lua, val, status.unwrap_or(200))
        })?,
    )?;

    t.set(
        "json",
        lua.create_function(|lua, (val, status): (Value, Option<u16>)| {
            build_json_response(lua, val, status.unwrap_or(200))
        })?,
    )?;

    t.set(
        "redirect",
        lua.create_function(
            |lua, (location, status, opts): (String, Option<u16>, Option<Table>)| {
                let allow_external = opts
                    .as_ref()
                    .and_then(|o| o.get::<bool>("allow_external").ok())
                    .unwrap_or(false);
                build_redirect_response_with(
                    lua,
                    &location,
                    status.unwrap_or(302),
                    allow_external,
                    None,
                )
            },
        )?,
    )?;

    t.set(
        "text",
        lua.create_function(
            |lua, (body, status, ct): (String, Option<u16>, Option<String>)| {
                build_text_response(
                    lua,
                    &body,
                    status.unwrap_or(200),
                    ct.as_deref().unwrap_or("text/plain; charset=utf-8"),
                )
            },
        )?,
    )?;

    t.set(
        "not_found",
        lua.create_function(|lua, body: Option<String>| build_not_found_marker(lua, body))?,
    )?;

    t.set(
        "url_decode",
        lua.create_function(|_, s: String| Ok(url_decode(&s)))?,
    )?;

    t.set(
        "parse_form",
        lua.create_function(|lua, body: String| parse_form_to_table(lua, &body))?,
    )?;

    middleware::register_all(lua, &t)?;

    Ok(t)
}

impl UserData for OrbRouter {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        // Fluent: app:mount(prefix, dir) -> app
        methods.add_function(
            "mount",
            |_, (ud, prefix, dir): (AnyUserData, String, String)| {
                let router = ud.borrow::<OrbRouter>()?.clone();
                router.mount_directory(&prefix, &dir)?;
                Ok(ud)
            },
        );

        // Fluent: app:mount_dir(dir) -> app
        //
        // Mounts every route file inside `dir` at its natural path (relative
        // to the directory), without an extra URL prefix. `app:mount(prefix,
        // dir)` is the variant that adds a prefix.
        methods.add_function("mount_dir", |_, (ud, dir): (AnyUserData, String)| {
            let router = ud.borrow::<OrbRouter>()?.clone();
            router.mount_directory("", &dir)?;
            Ok(ud)
        });

        // Fluent: app:static(prefix, dir) -> app
        methods.add_function(
            "static",
            |_, (ud, prefix, dir): (AnyUserData, String, String)| {
                let router = ud.borrow::<OrbRouter>()?.clone();
                crate::runtime::cache::register_static_mount(&prefix, &dir);
                let mut st = router
                    .state
                    .write()
                    .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;
                st.statics.push(StaticMount { prefix, dir });
                Ok(ud)
            },
        );

        // Fluent: app:use(middleware_fn) -> app
        methods.add_function("use", |lua, (ud, mw): (AnyUserData, Function)| {
            let router = ud.borrow::<OrbRouter>()?.clone();
            let key = lua.create_registry_value(mw)?;
            let mut st = router
                .state
                .write()
                .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;
            st.middlewares.push(key);
            Ok(ud)
        });

        // Fluent HTTP methods: get, post, put, patch, delete
        for (lua_name, http_method) in [
            ("get", "GET"),
            ("post", "POST"),
            ("put", "PUT"),
            ("patch", "PATCH"),
            ("delete", "DELETE"),
        ] {
            methods.add_function(
                lua_name,
                move |lua, args: mlua::Variadic<Value>| {
                    if args.len() < 3 {
                        return Err(mlua::Error::RuntimeError(format!(
                            "router:{lua_name}(pattern, [middlewares...], handler) expects at least pattern and handler"
                        )));
                    }
                    let Value::UserData(ud) = args[0].clone() else {
                        return Err(mlua::Error::RuntimeError("expected router userdata".into()));
                    };
                    let Value::String(pat_s) = &args[1] else {
                        return Err(mlua::Error::RuntimeError("expected route pattern string".into()));
                    };
                    let pattern = pat_s.to_str()?.to_string();

                    let mut funcs = Vec::with_capacity(args.len() - 2);
                    for v in &args[2..] {
                        let Value::Function(f) = v.clone() else {
                            return Err(mlua::Error::RuntimeError(
                                "route middlewares and handler must be functions".into(),
                            ));
                        };
                        funcs.push(f);
                    }

                    // Compose optional route-level middlewares around the final handler using
                    // pure Luau closures so `next()` never creates per-request Rust closures.
                    let mut composed = funcs.pop().unwrap();
                    if !funcs.is_empty() {
                        let composer: Function =
                            match lua.named_registry_value::<Value>("__ob_compose_route_mw")? {
                                Value::Function(f) => f,
                                _ => {
                                    let f: Function = lua
                                        .load(
                                            r#"return function(mw, next_fn)
                                                return function(ctx)
                                                    return mw(ctx, function()
                                                        return next_fn(ctx)
                                                    end)
                                                end
                                            end"#,
                                        )
                                        .set_name("=ob:router")
                                        .eval()?;
                                    lua.set_named_registry_value(
                                        "__ob_compose_route_mw",
                                        f.clone(),
                                    )?;
                                    f
                                }
                            };
                        for mw in funcs.into_iter().rev() {
                            composed = composer.call((mw, composed))?;
                        }
                    }

                    let router = ud.borrow::<OrbRouter>()?.clone();
                    let key = lua.create_registry_value(composed)?;
                    let mut st = router
                        .state
                        .write()
                        .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;
                    st.routes.push(RouteEntry {
                        method: Some(http_method.to_string()),
                        pattern: RoutePattern::parse(&pattern),
                        handler: RouteHandler::Programmatic(key),
                    });
                    OrbRouter::sort_routes(&mut st);
                    Ok(ud)
                },
            );
        }

        // Fluent: app:not_found(fn) -> app
        methods.add_function(
            "not_found",
            |lua, (ud, handler): (AnyUserData, Function)| {
                let router = ud.borrow::<OrbRouter>()?.clone();
                let key = lua.create_registry_value(handler)?;
                let mut st = router
                    .state
                    .write()
                    .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;
                st.not_found_fn = Some(key);
                Ok(ud)
            },
        );

        // app:handle(req) -> response
        methods.add_async_method("handle", |lua, this, req: Table| async move {
            this.handle_request_async(&lua, req).await
        });

        // app:test_request(method, path, opts?) -> response (in-process HTTP test, zero TCP sockets)
        methods.add_async_method(
            "test_request",
            |lua, this, (method, raw_path, opts): (String, String, Option<Table>)| async move {
                let req = lua.create_table()?;
                req.set("method", method.to_ascii_uppercase())?;

                let (clean_path, qs) = match raw_path.split_once('?') {
                    Some((p, q)) => (p.to_string(), q.to_string()),
                    None => (raw_path.clone(), String::new()),
                };
                req.set("path", clean_path)?;
                req.set("raw_path", raw_path)?;
                req.set("query_string", qs.clone())?;

                let query_tbl = lua.create_table()?;
                if !qs.is_empty() {
                    for pair in qs.split('&').filter(|s| !s.is_empty()) {
                        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
                        query_tbl.set(k, v)?;
                    }
                }
                req.set("query", query_tbl)?;

                let headers = lua.create_table()?;
                let mut body_str = String::new();

                if let Some(opt) = opts {
                    if let Ok(h) = opt.get::<Table>("headers") {
                        for pair in h.pairs::<String, String>() {
                            let (k, v) = pair?;
                            headers.set(k.to_ascii_lowercase(), v)?;
                        }
                    }
                    if let Ok(cookies) = opt.get::<Table>("cookies") {
                        let mut parts = Vec::new();
                        for pair in cookies.pairs::<String, String>() {
                            let (k, v) = pair?;
                            parts.push(format!("{k}={v}"));
                        }
                        if !parts.is_empty() {
                            headers.set("cookie", parts.join("; "))?;
                        }
                    }
                    if let Ok(json_val) = opt.get::<Value>("json") {
                        if !matches!(json_val, Value::Nil) {
                            body_str = serde_json::to_string(&json_val).map_err(|e| {
                                mlua::Error::RuntimeError(format!("test_request json: {e}"))
                            })?;
                            if headers
                                .get::<Value>("content-type")
                                .map(|v| matches!(v, Value::Nil))
                                .unwrap_or(true)
                            {
                                headers.set("content-type", "application/json")?;
                            }
                        }
                    } else if let Ok(b) = opt.get::<String>("body") {
                        body_str = b;
                    }
                }

                req.set("headers", headers)?;
                req.set("body", body_str)?;
                req.set("remote_addr", "127.0.0.1")?;

                let res = this.handle_request_async(&lua, req).await?;
                if let Value::Table(ref res_tbl) = res {
                    let body_for_json = res_tbl.get::<String>("body").unwrap_or_default();
                    res_tbl.set(
                        "json",
                        lua.create_function(move |lua, _: mlua::MultiValue| {
                            let parsed: serde_json::Value = serde_json::from_str(&body_for_json)
                                .map_err(|e| {
                                    mlua::Error::RuntimeError(format!("response.json(): {e}"))
                                })?;
                            lua.to_value(&parsed)
                        })?,
                    )?;
                }
                Ok(res)
            },
        );

        // app:handler() -> async function(req) suitable for http.serve (supports http.fetch, etc.)
        methods.add_method("handler", |lua, this, ()| {
            let router = this.clone();
            lua.create_async_function(move |lua, req: Table| {
                let router = router.clone();
                async move { router.handle_request_async(&lua, req).await }
            })
        });

        // app:routes() -> list of registered route patterns (for diagnostics)
        methods.add_method("routes", |lua, this, ()| {
            let st = this
                .state
                .read()
                .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;
            let list = lua.create_table()?;
            for (i, entry) in st.routes.iter().enumerate() {
                let item = lua.create_table()?;
                item.set("method", entry.method.as_deref().unwrap_or("ANY"))?;
                item.set("pattern", entry.pattern.raw.as_str())?;
                list.set(i + 1, item)?;
            }
            Ok(list)
        });
    }
}
