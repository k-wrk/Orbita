use super::*;

impl OrbRouter {
    pub(super) fn handle_request(&self, lua: &Lua, req: Table) -> LuaResult<Value> {
        let method = req
            .get::<String>("method")
            .unwrap_or_else(|_| "GET".to_string())
            .to_ascii_uppercase();
        let raw_path = req
            .get::<String>("path")
            .unwrap_or_else(|_| "/".to_string());
        let decoded_path = url_decode(&raw_path);

        // 0. Built-in Orbita client runtime & Live Reload endpoints
        if method == "GET" {
            if decoded_path == "/__orbita/live" && !self.is_prod() {
                let boot_id = crate::watch::watch_boot_id().to_string();
                let resp = build_text_response(lua, &boot_id, 200, "text/plain; charset=utf-8")?;
                if let Value::Table(ref t) = resp
                    && let Ok(h) = t.get::<Table>("headers")
                {
                    h.set("Cache-Control", "no-store")?;
                }
                return Ok(resp);
            }
            if decoded_path == "/__orbita/client.js" && !self.is_prod() {
                let script = build_orbita_client_js();
                return build_text_response(
                    lua,
                    &script,
                    200,
                    "application/javascript; charset=utf-8",
                );
            }
            if decoded_path == "/__orbita/debug" && !self.is_prod() {
                return self.render_dev_profiler(lua);
            }
            if let Some(resp) = self.builtin_health(lua, &req, &decoded_path)? {
                return Ok(resp);
            }
        }

        // 1. Check static mounts first for GET/HEAD
        if (method == "GET" || method == "HEAD")
            && let Some(static_resp) =
                self.try_serve_static(lua, &req, &method, &raw_path, &decoded_path)?
        {
            return Ok(static_resp);
        }

        // 2. Build enriched ctx table
        let ctx_tbl = build_request_ctx(lua, &req, &method, &raw_path, &decoded_path)?;

        // 3. Snapshot middlewares
        let mw_keys: Vec<Function> = {
            let st = self
                .state
                .read()
                .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;
            if st.middlewares.is_empty() {
                Vec::new()
            } else {
                let mut out = Vec::with_capacity(st.middlewares.len());
                for key in &st.middlewares {
                    out.push(lua.registry_value::<Function>(key)?);
                }
                out
            }
        };

        // 4. Fast path when no middlewares are registered (zero closure allocation!)
        let res = if mw_keys.is_empty() {
            self.dispatch_matched(lua, ctx_tbl.clone())?
        } else {
            let router_clone = self.clone();
            let ctx_for_dispatch = ctx_tbl.clone();
            let core_dispatch = lua.create_function(move |lua, ()| {
                router_clone.dispatch_matched(lua, ctx_for_dispatch.clone())
            })?;

            let mut next_fn = core_dispatch;
            for mw in mw_keys.into_iter().rev() {
                let ctx_for_mw = ctx_tbl.clone();
                let captured_next = next_fn;
                next_fn = lua.create_function(move |_, ()| {
                    mw.call::<Value>((ctx_for_mw.clone(), captured_next.clone()))
                })?;
            }
            next_fn.call::<Value>(())?
        };
        self.finalize_response(lua, res, &ctx_tbl)
    }

    pub(super) async fn handle_request_async(&self, lua: &Lua, req: Table) -> LuaResult<Value> {
        let method = req
            .get::<String>("method")
            .unwrap_or_else(|_| "GET".to_string())
            .to_ascii_uppercase();
        let raw_path = req
            .get::<String>("path")
            .unwrap_or_else(|_| "/".to_string());
        let decoded_path = url_decode(&raw_path);

        // 0. Built-in Orbita client runtime & Live Reload endpoints
        if method == "GET" {
            if decoded_path == "/__orbita/live" && !self.is_prod() {
                let boot_id = crate::watch::watch_boot_id().to_string();
                let resp = build_text_response(lua, &boot_id, 200, "text/plain; charset=utf-8")?;
                if let Value::Table(ref t) = resp
                    && let Ok(h) = t.get::<Table>("headers")
                {
                    h.set("Cache-Control", "no-store")?;
                }
                return Ok(resp);
            }
            if decoded_path == "/__orbita/client.js" && !self.is_prod() {
                let script = build_orbita_client_js();
                return build_text_response(
                    lua,
                    &script,
                    200,
                    "application/javascript; charset=utf-8",
                );
            }
            if decoded_path == "/__orbita/debug" && !self.is_prod() {
                return self.render_dev_profiler(lua);
            }
            if let Some(resp) = self.builtin_health(lua, &req, &decoded_path)? {
                return Ok(resp);
            }
        }

        // 1. Check static mounts first for GET/HEAD
        if (method == "GET" || method == "HEAD")
            && let Some(static_resp) =
                self.try_serve_static(lua, &req, &method, &raw_path, &decoded_path)?
        {
            return Ok(static_resp);
        }

        // 2. Build enriched ctx table
        let ctx_tbl = build_request_ctx(lua, &req, &method, &raw_path, &decoded_path)?;

        // 3. Snapshot middlewares
        let mw_keys: Vec<Function> = {
            let st = self
                .state
                .read()
                .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;
            if st.middlewares.is_empty() {
                Vec::new()
            } else {
                let mut out = Vec::with_capacity(st.middlewares.len());
                for key in &st.middlewares {
                    out.push(lua.registry_value::<Function>(key)?);
                }
                out
            }
        };

        // 4. Fast path when no middlewares are registered
        let res = if mw_keys.is_empty() {
            self.dispatch_matched_async(lua, ctx_tbl.clone()).await?
        } else {
            let router_clone = self.clone();
            let ctx_for_dispatch = ctx_tbl.clone();
            let core_dispatch = lua.create_async_function(move |lua, ()| {
                let router = router_clone.clone();
                let ctx = ctx_for_dispatch.clone();
                async move { router.dispatch_matched_async(&lua, ctx).await }
            })?;

            let mut next_fn = core_dispatch;
            for mw in mw_keys.into_iter().rev() {
                let ctx_for_mw = ctx_tbl.clone();
                let captured_next = next_fn;
                next_fn = lua.create_async_function(move |_, ()| {
                    let mw = mw.clone();
                    let ctx = ctx_for_mw.clone();
                    let next = captured_next.clone();
                    async move { mw.call_async::<Value>((ctx, next)).await }
                })?;
            }
            next_fn.call_async::<Value>(()).await?
        };
        self.finalize_response(lua, res, &ctx_tbl)
    }

    pub(super) async fn dispatch_matched_async(
        &self,
        lua: &Lua,
        ctx_tbl: Table,
    ) -> LuaResult<Value> {
        let method = ctx_tbl
            .get::<String>("method")
            .unwrap_or_else(|_| "GET".to_string());
        let decoded_path = ctx_tbl
            .get::<String>("path")
            .unwrap_or_else(|_| "/".to_string());

        enum Matched {
            Programmatic {
                func: Function,
                params: HashMap<String, String>,
            },
            File {
                route: PairedRoute,
                layouts: Vec<PairedRoute>,
                error_page: Option<PairedRoute>,
                params: HashMap<String, String>,
            },
            None,
        }

        let matched = {
            let st = self
                .state
                .read()
                .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;

            let norm_path = if decoded_path == "/" {
                "/".to_string()
            } else {
                let t = decoded_path.trim_end_matches('/');
                if t.is_empty() {
                    "/".to_string()
                } else {
                    t.to_string()
                }
            };

            let static_hit = st
                .static_index
                .get(&(Some(method.clone()), norm_path.clone()))
                .or_else(|| st.static_index.get(&(None, norm_path)))
                .copied();

            let mut found = Matched::None;
            if let Some(idx) = static_hit {
                let entry = &st.routes[idx];
                found = match &entry.handler {
                    RouteHandler::Programmatic(key) => Matched::Programmatic {
                        func: lua.registry_value::<Function>(key)?,
                        params: HashMap::new(),
                    },
                    RouteHandler::File {
                        route,
                        layouts,
                        error_page,
                    } => Matched::File {
                        route: route.clone(),
                        layouts: layouts.clone(),
                        error_page: error_page.clone(),
                        params: HashMap::new(),
                    },
                };
            } else {
                let trimmed = decoded_path.trim_matches('/');
                let parts: Vec<&str> = if trimmed.is_empty() {
                    Vec::new()
                } else {
                    trimmed.split('/').collect()
                };
                let mut params = HashMap::new();
                if let Some(idx) = st.dynamic_trie.lookup(&parts, &method, &mut params) {
                    let entry = &st.routes[idx];
                    found = match &entry.handler {
                        RouteHandler::Programmatic(key) => Matched::Programmatic {
                            func: lua.registry_value::<Function>(key)?,
                            params,
                        },
                        RouteHandler::File {
                            route,
                            layouts,
                            error_page,
                        } => Matched::File {
                            route: route.clone(),
                            layouts: layouts.clone(),
                            error_page: error_page.clone(),
                            params,
                        },
                    };
                }
            }
            found
        };

        match matched {
            Matched::Programmatic { func, params } => {
                set_ctx_params(lua, &ctx_tbl, &params)?;
                match func.call_async::<Value>(ctx_tbl.clone()).await {
                    Ok(val) => Ok(val),
                    Err(e) => self.render_error(lua, &e.to_string(), &ctx_tbl, None),
                }
            }
            Matched::File {
                route,
                layouts,
                error_page,
                params,
            } => {
                set_ctx_params(lua, &ctx_tbl, &params)?;
                match self.execute_file_route(lua, &route, &layouts, &ctx_tbl, &method) {
                    Ok(val) => Ok(val),
                    Err(e) => self.render_error(lua, &e.to_string(), &ctx_tbl, error_page.as_ref()),
                }
            }
            Matched::None => self.render_not_found(lua, &ctx_tbl, None),
        }
    }

    pub(super) fn dispatch_matched(&self, lua: &Lua, ctx_tbl: Table) -> LuaResult<Value> {
        let method = ctx_tbl
            .get::<String>("method")
            .unwrap_or_else(|_| "GET".to_string());
        let decoded_path = ctx_tbl
            .get::<String>("path")
            .unwrap_or_else(|_| "/".to_string());

        // Find matching route
        enum Matched {
            Programmatic {
                func: Function,
                params: HashMap<String, String>,
            },
            File {
                route: PairedRoute,
                layouts: Vec<PairedRoute>,
                error_page: Option<PairedRoute>,
                params: HashMap<String, String>,
            },
            None,
        }

        let matched = {
            let st = self
                .state
                .read()
                .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;

            // Normalize path for O(1) static route lookup
            let norm_path = if decoded_path == "/" {
                "/".to_string()
            } else {
                let t = decoded_path.trim_end_matches('/');
                if t.is_empty() {
                    "/".to_string()
                } else {
                    t.to_string()
                }
            };

            let static_hit = st
                .static_index
                .get(&(Some(method.clone()), norm_path.clone()))
                .or_else(|| st.static_index.get(&(None, norm_path)))
                .copied();

            let mut found = Matched::None;
            if let Some(idx) = static_hit {
                let entry = &st.routes[idx];
                found = match &entry.handler {
                    RouteHandler::Programmatic(key) => Matched::Programmatic {
                        func: lua.registry_value::<Function>(key)?,
                        params: HashMap::new(),
                    },
                    RouteHandler::File {
                        route,
                        layouts,
                        error_page,
                    } => Matched::File {
                        route: route.clone(),
                        layouts: layouts.clone(),
                        error_page: error_page.clone(),
                        params: HashMap::new(),
                    },
                };
            } else {
                // O(segments) radix trie lookup for dynamic routes
                let trimmed = decoded_path.trim_matches('/');
                let parts: Vec<&str> = if trimmed.is_empty() {
                    Vec::new()
                } else {
                    trimmed.split('/').collect()
                };
                let mut params = HashMap::new();
                if let Some(idx) = st.dynamic_trie.lookup(&parts, &method, &mut params) {
                    let entry = &st.routes[idx];
                    found = match &entry.handler {
                        RouteHandler::Programmatic(key) => Matched::Programmatic {
                            func: lua.registry_value::<Function>(key)?,
                            params,
                        },
                        RouteHandler::File {
                            route,
                            layouts,
                            error_page,
                        } => Matched::File {
                            route: route.clone(),
                            layouts: layouts.clone(),
                            error_page: error_page.clone(),
                            params,
                        },
                    };
                }
            }
            found
        };

        match matched {
            Matched::Programmatic { func, params } => {
                set_ctx_params(lua, &ctx_tbl, &params)?;
                match func.call::<Value>(ctx_tbl.clone()) {
                    Ok(val) => Ok(val),
                    Err(e) => self.render_error(lua, &e.to_string(), &ctx_tbl, None),
                }
            }
            Matched::File {
                route,
                layouts,
                error_page,
                params,
            } => {
                set_ctx_params(lua, &ctx_tbl, &params)?;
                match self.execute_file_route(lua, &route, &layouts, &ctx_tbl, &method) {
                    Ok(val) => Ok(val),
                    Err(e) => self.render_error(lua, &e.to_string(), &ctx_tbl, error_page.as_ref()),
                }
            }
            Matched::None => self.render_not_found(lua, &ctx_tbl, None),
        }
    }
}
