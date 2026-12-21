use super::*;

/// The data loader of a route table: the `load` export, or `None` when the route has none.
/// The old name `loader` was removed in 0.9.17: exporting it is an error, not a missing loader.
pub(super) fn route_load_fn(tbl: &Table) -> LuaResult<Option<Function>> {
    if let Ok(f) = tbl.get::<Function>("load") {
        return Ok(Some(f));
    }
    if tbl.get::<Function>("loader").is_ok() {
        return Err(mlua::Error::RuntimeError(
            "a route file exports `loader`, which was removed in 0.9.17: rename it to `load`"
                .into(),
        ));
    }
    Ok(None)
}

/// `t("text", { name = "Ana" })` in a template: the text in the language of this request (`ctx.locale`, set by
/// `router.locale` or by the app), or in `[app] locale` when none is set. A text with no translation comes back as it is,
/// so the English sentence can be the key.
fn install_t(lua: &Lua, data: &Table, ctx: &Table) -> LuaResult<()> {
    if data.raw_get::<Value>("t")? != Value::Nil {
        return Ok(());
    }
    // Pure Lua factory cached in the registry so `t` never captures a Rust-owned
    // `mlua::Table` handle to `ctx` (which would form an uncollectable cycle with
    // `ctx.page = data_tbl` and leak every SSR request's tables).
    let factory: Function = match lua.named_registry_value::<Value>("__ob_make_t")? {
        Value::Function(f) => f,
        _ => {
            let f: Function = lua
                .load(
                    r#"return function(ctx)
                        return function(key, params)
                            local loc = ctx.locale
                            if loc == "" then loc = nil end
                            return require("ob:i18n").t(key, params, loc)
                        end
                    end"#,
                )
                .eval()?;
            lua.set_named_registry_value("__ob_make_t", f.clone())?;
            f
        }
    };
    let t_fn: Function = factory.call(ctx.clone())?;
    data.raw_set("t", t_fn)
}

impl OrbRouter {
    pub(super) async fn execute_file_route(
        &self,
        lua: &Lua,
        route: &PairedRoute,
        layouts: &[PairedRoute],
        ctx_tbl: &Table,
        method: &str,
    ) -> LuaResult<Value> {
        // Case 1: route based on an HTML template (`.html` alone or paired with `.tyl` + `.css`)
        if let Some(ref tpl_key) = route.template_key {
            let data_tbl = lua.create_table()?;
            data_tbl.set("ctx", ctx_tbl.clone())?;
            data_tbl.set("path", ctx_tbl.get::<String>("path").unwrap_or_default())?;
            install_t(lua, &data_tbl, ctx_tbl)?;
            data_tbl.set(
                "params",
                ctx_tbl.get::<Value>("params").unwrap_or(Value::Nil),
            )?;
            data_tbl.set("query", ctx_tbl.get::<Value>("query").unwrap_or(Value::Nil))?;
            data_tbl.set(
                "flash",
                ctx_tbl.get::<Value>("flash_messages").unwrap_or(Value::Nil),
            )?;
            data_tbl.set(
                "csrf_token",
                ctx_tbl.get::<Value>("csrf_token").unwrap_or(Value::Nil),
            )?;

            if let Some(ref script_key) = route.script_key {
                let exported = self.load_module(lua, script_key)?;
                match exported {
                    Value::Function(func) => {
                        let res = func.call_async::<Value>(ctx_tbl.clone()).await?;
                        if is_special_response(&res) {
                            return Ok(res);
                        }
                        if let Value::Table(tbl) = res {
                            merge_table(&data_tbl, &tbl)?;
                        }
                    }
                    Value::Table(tbl) => {
                        // Registers components declared in `components = { TaskCard = ... }`
                        if let Ok(comps) = tbl.get::<Table>("components") {
                            merge_table(&data_tbl, &comps)?;
                        }

                        if let Ok(method_fn) = tbl.get::<Function>(method) {
                            let res = method_fn.call_async::<Value>(ctx_tbl.clone()).await?;
                            if is_special_response(&res) {
                                return Ok(res);
                            }
                            if let Value::Table(t) = res {
                                merge_table(&data_tbl, &t)?;
                            }
                        } else if method == "POST" && tbl.contains_key("action")? {
                            let action_fn = tbl.get::<Function>("action")?;
                            let action_res = action_fn.call_async::<Value>(ctx_tbl.clone()).await?;
                            if is_special_response(&action_res) {
                                return Ok(action_res);
                            }
                            if let Some(load_fn) = route_load_fn(&tbl)? {
                                let lr = load_fn.call_async::<Value>(ctx_tbl.clone()).await?;
                                if is_special_response(&lr) {
                                    return Ok(lr);
                                }
                                if let Value::Table(t) = lr {
                                    merge_table(&data_tbl, &t)?;
                                }
                            }
                            if let Value::Table(t) = action_res {
                                merge_table(&data_tbl, &t)?;
                            }
                        } else if let Some(load_fn) = route_load_fn(&tbl)? {
                            let lr = load_fn.call_async::<Value>(ctx_tbl.clone()).await?;
                            if is_special_response(&lr) {
                                return Ok(lr);
                            }
                            if let Value::Table(t) = lr {
                                merge_table(&data_tbl, &t)?;
                            }
                        }
                    }
                    _ => {}
                }
            }

            // The layouts read what the page returned as `ctx.page` (`{{ ctx.page.title }}`), so the title of the
            // page does not have to be worked out a second time in `_layout`.
            ctx_tbl.set("page", data_tbl.clone())?;
            let mut rendered =
                self.render_paired_template(lua, tpl_key, route.style_key.as_deref(), data_tbl)?;
            if let Some(resp) = self.partial_response(lua, ctx_tbl, &rendered)? {
                return Ok(resp);
            }
            rendered = self
                .apply_layouts_to_html(lua, rendered, layouts, ctx_tbl)
                .await?;
            return build_html_response(lua, Value::String(lua.create_string(&rendered)?), 200);
        }

        // Case 2: script-only route (`.luax` or API `.tyl`)
        let Some(ref module_key) = route.script_key else {
            return build_text_response(lua, "Empty route", 500, "text/plain; charset=utf-8");
        };
        let exported = self.load_module(lua, module_key)?;

        let result = match exported {
            // Astro-style: `return function(ctx) ... end`
            Value::Function(func) => func.call_async::<Value>(ctx_tbl.clone()).await?,
            // Table: API route (`GET`/`POST`/...) or Fullstack (`load`/`action`/`page`)
            Value::Table(tbl) => {
                if let Ok(method_fn) = tbl.get::<Function>(method) {
                    method_fn.call_async::<Value>(ctx_tbl.clone()).await?
                } else if method == "POST" && tbl.contains_key("action")? {
                    let action_fn = tbl.get::<Function>("action")?;
                    let action_res = action_fn.call_async::<Value>(ctx_tbl.clone()).await?;
                    if is_special_response(&action_res) {
                        return Ok(action_res);
                    }
                    if let Ok(page_fn) = tbl.get::<Function>("page") {
                        let loader_data = if let Some(loader_fn) = route_load_fn(&tbl)? {
                            loader_fn.call_async::<Value>(ctx_tbl.clone()).await?
                        } else {
                            Value::Nil
                        };
                        let props = lua.create_table()?;
                        props.set("data", loader_data)?;
                        props.set("action_data", action_res)?;
                        props.set("ctx", ctx_tbl.clone())?;
                        page_fn.call_async::<Value>(props).await?
                    } else {
                        action_res
                    }
                } else if (method == "GET" || method == "HEAD") && tbl.contains_key("page")? {
                    let loader_data = if let Some(loader_fn) = route_load_fn(&tbl)? {
                        let lr = loader_fn.call_async::<Value>(ctx_tbl.clone()).await?;
                        if is_special_response(&lr) {
                            return Ok(lr);
                        }
                        lr
                    } else {
                        Value::Nil
                    };
                    let page_fn = tbl.get::<Function>("page")?;
                    let props = lua.create_table()?;
                    props.set("data", loader_data)?;
                    props.set("ctx", ctx_tbl.clone())?;
                    page_fn.call_async::<Value>(props).await?
                } else if (method == "GET" || method == "HEAD")
                    && let Some(loader_fn) = route_load_fn(&tbl)?
                {
                    // A route with only `load` and no template: it can still answer with a redirect or any other
                    // response, so a redirect-only route does not need an empty `.html` beside it.
                    let lr = loader_fn.call_async::<Value>(ctx_tbl.clone()).await?;
                    if is_special_response(&lr) {
                        return Ok(lr);
                    }
                    return error_response(lua, ctx_tbl, 405, None, None, || {
                        build_text_response(
                            lua,
                            "Method Not Allowed",
                            405,
                            "text/plain; charset=utf-8",
                        )
                    });
                } else {
                    return error_response(lua, ctx_tbl, 405, None, None, || {
                        build_text_response(
                            lua,
                            "Method Not Allowed",
                            405,
                            "text/plain; charset=utf-8",
                        )
                    });
                }
            }
            other => other,
        };

        // If the result is a .luax VNode, wrap it in the `_layout` files of the hierarchy
        if is_vnode(&result) && !layouts.is_empty() {
            let html = render_vnode(&result)?;
            if let Some(resp) = self.partial_response(lua, ctx_tbl, &html)? {
                return Ok(resp);
            }
            let wrapped = self
                .apply_layouts_to_html(lua, html, layouts, ctx_tbl)
                .await?;
            return build_html_response(lua, Value::String(lua.create_string(&wrapped)?), 200);
        }

        Ok(result)
    }

    pub(super) fn render_paired_template(
        &self,
        lua: &Lua,
        tpl_key: &str,
        style_key: Option<&str>,
        data_tbl: Table,
    ) -> LuaResult<String> {
        let ctx = {
            let st = self
                .state
                .read()
                .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;
            st.ctx.clone()
        };
        let (compiled, chunk_name) =
            crate::runtime::cache::get_or_compile_template_file(&ctx, tpl_key)?;
        let mut html =
            render_compiled_template(lua, &compiled, Some(data_tbl), &chunk_name, Some(&ctx))?;
        if let Some(css_key) = style_key
            && let Ok(css) = read_module_code(&ctx, css_key)
        {
            html = format!("<style>{css}</style>{html}");
        }
        Ok(html)
    }

    pub(super) async fn apply_layouts_to_html(
        &self,
        lua: &Lua,
        mut html: String,
        layouts: &[PairedRoute],
        ctx_tbl: &Table,
    ) -> LuaResult<String> {
        for layout in layouts.iter().rev() {
            if let Some(ref tpl_key) = layout.template_key {
                let data_tbl = lua.create_table()?;
                data_tbl.set("children", html.as_str())?;
                data_tbl.set("ctx", ctx_tbl.clone())?;
                install_t(lua, &data_tbl, ctx_tbl)?;
                data_tbl.set(
                    "flash",
                    ctx_tbl.get::<Value>("flash_messages").unwrap_or(Value::Nil),
                )?;
                data_tbl.set(
                    "csrf_token",
                    ctx_tbl.get::<Value>("csrf_token").unwrap_or(Value::Nil),
                )?;
                if let Some(ref script_key) = layout.script_key {
                    let exported = self.load_module(lua, script_key)?;
                    match exported {
                        Value::Function(f) => {
                            if let Value::Table(t) = f.call_async::<Value>(ctx_tbl.clone()).await? {
                                merge_table(&data_tbl, &t)?;
                            }
                        }
                        Value::Table(tbl) => {
                            if let Ok(comps) = tbl.get::<Table>("components") {
                                merge_table(&data_tbl, &comps)?;
                            }
                            if let Some(load_fn) = route_load_fn(&tbl)?
                                && let Value::Table(t) =
                                    load_fn.call_async::<Value>(ctx_tbl.clone()).await?
                            {
                                merge_table(&data_tbl, &t)?;
                            }
                        }
                        _ => {}
                    }
                }
                html = self.render_paired_template(
                    lua,
                    tpl_key,
                    layout.style_key.as_deref(),
                    data_tbl,
                )?;
            } else if let Some(ref script_key) = layout.script_key {
                let layout_val = self.load_module(lua, script_key)?;
                if let Value::Function(layout_fn) = layout_val {
                    let raw_child = lua.create_table()?;
                    raw_child.set("__orb_vnode", true)?;
                    raw_child.set("__orb_raw", true)?;
                    raw_child.set("html", html.as_str())?;
                    let props = lua.create_table()?;
                    props.set("children", raw_child)?;
                    props.set("ctx", ctx_tbl.clone())?;
                    let res = layout_fn.call_async::<Value>(props).await?;
                    html = match res {
                        Value::String(s) => s.to_str()?.to_string(),
                        other => render_vnode(&other)?,
                    };
                }
            }
        }
        Ok(html)
    }

    pub(super) async fn finalize_response(
        &self,
        lua: &Lua,
        val: Value,
        ctx_tbl: &Table,
    ) -> LuaResult<Value> {
        let mut resp = match val {
            Value::Table(ref tbl) if tbl.get::<bool>("__orb_not_found").unwrap_or(false) => {
                let custom_msg = tbl.get::<String>("body").ok();
                self.render_not_found(lua, ctx_tbl, custom_msg.as_deref())
                    .await?
            }
            Value::Table(ref tbl) if tbl.get::<bool>("__orb_vnode").unwrap_or(false) => {
                build_html_response(lua, val, 200)?
            }
            other => other,
        };

        // Anexa automaticamente quaisquer cookies definidos via `ctx:set_cookie` / `ctx:clear_cookie`
        if let Ok(pending) = ctx_tbl.get::<Table>("__set_cookies") {
            let count = pending.raw_len();
            if count > 0 {
                if let Value::Table(ref resp_tbl) = resp {
                    let hdrs = match resp_tbl.get::<Table>("headers") {
                        Ok(h) => h,
                        Err(_) => {
                            let h = lua.create_table()?;
                            resp_tbl.set("headers", h.clone())?;
                            h
                        }
                    };
                    let cookies_arr = lua.create_table()?;
                    for i in 1..=count {
                        if let Ok(c) = pending.raw_get::<String>(i) {
                            cookies_arr.set(i, c)?;
                        }
                    }
                    hdrs.set("Set-Cookie", cookies_arr)?;
                } else {
                    let wrapped = build_text_response(lua, "", 200, "text/plain; charset=utf-8")?;
                    if let Value::Table(ref resp_tbl) = wrapped
                        && let Ok(hdrs) = resp_tbl.get::<Table>("headers")
                    {
                        hdrs.set("Set-Cookie", pending)?;
                    }
                    resp = wrapped;
                }
            }
        }

        // Echo the request id so a client (or the proxy) can quote it when reporting a problem.
        if let (Value::Table(resp_tbl), Ok(id)) = (&resp, ctx_tbl.raw_get::<String>("request_id")) {
            let hdrs = match resp_tbl.get::<Table>("headers") {
                Ok(h) => h,
                Err(_) => {
                    let h = lua.create_table()?;
                    resp_tbl.set("headers", h.clone())?;
                    h
                }
            };
            let already = hdrs
                .pairs::<String, Value>()
                .flatten()
                .any(|(k, _)| k.eq_ignore_ascii_case("x-request-id"));
            if !already {
                hdrs.set("X-Request-Id", id)?;
            }
        }

        Ok(resp)
    }
}
