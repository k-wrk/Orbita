use super::*;

impl OrbRouter {
    pub(super) async fn render_not_found(
        &self,
        lua: &Lua,
        ctx_tbl: &Table,
        custom_msg: Option<&str>,
    ) -> LuaResult<Value> {
        let (nf_fn, nf_file) = {
            let st = self
                .state
                .read()
                .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;
            let f = match &st.not_found_fn {
                Some(k) => Some(lua.registry_value::<Function>(k)?),
                None => None,
            };
            (f, st.not_found_file.clone())
        };

        if let Some(func) = nf_fn {
            let res = func.call_async::<Value>(ctx_tbl.clone()).await?;
            if is_vnode(&res) {
                return build_html_response(lua, res, 404);
            }
            return Ok(res);
        }

        if let Some(ref nf) = nf_file {
            if let Some(ref tpl_key) = nf.template_key {
                let data_tbl = lua.create_table()?;
                data_tbl.set("ctx", ctx_tbl.clone())?;
                data_tbl.set("path", ctx_tbl.get::<String>("path").unwrap_or_default())?;
                if let Ok(html) =
                    self.render_paired_template(lua, tpl_key, nf.style_key.as_deref(), data_tbl)
                {
                    return build_html_response(lua, Value::String(lua.create_string(&html)?), 404);
                }
            } else if let Some(ref file_key) = nf.script_key
                && let Ok(Value::Function(func)) = self.load_module(lua, file_key)
            {
                let res = func.call_async::<Value>(ctx_tbl.clone()).await?;
                if is_vnode(&res) {
                    return build_html_response(lua, res, 404);
                }
                return Ok(res);
            }
        }

        let path = ctx_tbl
            .get::<String>("path")
            .unwrap_or_else(|_| "/".to_string());
        let msg = custom_msg
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("404 Not Found: {path}"));
        let detail = custom_msg
            .map(str::to_string)
            .unwrap_or_else(|| format!("No route matches {path}"));
        error_response(lua, ctx_tbl, 404, Some(&detail), None, || {
            build_text_response(lua, &msg, 404, "text/plain; charset=utf-8")
        })
    }

    pub(super) async fn render_error(
        &self,
        lua: &Lua,
        err_msg: &str,
        ctx_tbl: &Table,
        route_error_file: Option<&PairedRoute>,
    ) -> LuaResult<Value> {
        let is_prod = self.is_prod();
        let req_method = ctx_tbl
            .get::<String>("method")
            .unwrap_or_else(|_| "GET".to_string());
        let req_path = ctx_tbl.get::<String>("path").unwrap_or_default();
        let (global_error, project_dir, embedded_files) = {
            let st = self
                .state
                .read()
                .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;
            (
                st.error_file.clone(),
                st.ctx.project_dir.clone(),
                st.ctx.embedded_files.clone(),
            )
        };

        if is_prod {
            eprintln!("[500] {req_method} {req_path}: {err_msg}");
        } else {
            eprint!(
                "{}",
                crate::error_fmt::format_terminal_error(
                    err_msg,
                    &project_dir,
                    embedded_files.as_deref()
                )
            );
        }
        let public_err = if is_prod {
            "Internal Server Error"
        } else {
            err_msg
        };

        let chosen = route_error_file.cloned().or(global_error);

        if let Some(ref err_route) = chosen {
            if let Some(ref tpl_key) = err_route.template_key {
                let data_tbl = lua.create_table()?;
                data_tbl.set("error", public_err)?;
                data_tbl.set("ctx", ctx_tbl.clone())?;
                data_tbl.set("path", req_path.as_str())?;
                if let Ok(html) = self.render_paired_template(
                    lua,
                    tpl_key,
                    err_route.style_key.as_deref(),
                    data_tbl,
                ) {
                    return build_html_response(lua, Value::String(lua.create_string(&html)?), 500);
                }
            } else if let Some(ref file_key) = err_route.script_key
                && let Ok(Value::Function(func)) = self.load_module(lua, file_key)
            {
                let props = lua.create_table()?;
                props.set("error", public_err)?;
                props.set("ctx", ctx_tbl.clone())?;
                if let Ok(res) = func.call_async::<Value>(props).await {
                    if is_vnode(&res) {
                        return build_html_response(lua, res, 500);
                    }
                    return Ok(res);
                }
            }
        }

        if is_prod {
            // The cause stays in the server log; a client only learns it was a server error.
            return error_response(lua, ctx_tbl, 500, None, None, || {
                build_text_response(
                    lua,
                    "Internal Server Error",
                    500,
                    "text/plain; charset=utf-8",
                )
            });
        }

        // Dev mode: return JSON for explicit JSON API callers, or Laravel Ignition-style HTML page
        let wants_json = ctx_tbl
            .get::<Table>("headers")
            .ok()
            .and_then(|h| h.get::<String>("accept").ok())
            .map(|a| a.contains("application/json") && !a.contains("text/html"))
            .unwrap_or(false);

        if wants_json || ctx_wants_problem(ctx_tbl) {
            // Development only: the cause and its location, as extension members.
            let parsed = crate::error_fmt::parse_error(err_msg);
            let mut extras = serde_json::Map::new();
            extras.insert("kind".into(), serde_json::json!(parsed.kind));
            extras.insert("file".into(), serde_json::json!(parsed.primary_file));
            extras.insert("line".into(), serde_json::json!(parsed.primary_line));
            return build_problem_response(lua, ctx_tbl, 500, Some(&parsed.message), None, extras);
        }

        let mut params_vec = Vec::new();
        if let Ok(params_tbl) = ctx_tbl.get::<Table>("params") {
            for pair in params_tbl.pairs::<String, String>().flatten() {
                params_vec.push(pair);
            }
        }
        let req_query = ctx_tbl.get::<String>("raw_query").unwrap_or_default();

        let debug_info = crate::error_fmt::RequestDebugInfo {
            method: req_method,
            path: req_path,
            query: req_query,
            params: params_vec,
        };
        let html = crate::error_fmt::render_dev_error_html(
            err_msg,
            &debug_info,
            &project_dir,
            embedded_files.as_deref(),
        );
        build_html_response(lua, Value::String(lua.create_string(&html)?), 500)
    }

    pub(super) fn render_dev_profiler(&self, lua: &Lua) -> LuaResult<Value> {
        let (routes, statics_count, proj_dir) = {
            let st = self
                .state
                .read()
                .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;
            let list: Vec<(String, String)> = st
                .routes
                .iter()
                .map(|r| {
                    (
                        r.method.clone().unwrap_or_else(|| "ANY".to_string()),
                        r.pattern.raw.clone(),
                    )
                })
                .collect();
            (list, st.statics.len(), st.ctx.project_dir.clone())
        };
        let cfg = crate::config::AppConfig::load(&proj_dir);
        let tpl_cached = crate::runtime::cache::template_cache_len();
        let asset_cached = crate::runtime::cache::asset_cache_len();
        let boot_id = crate::watch::watch_boot_id();

        let mut rows_html = String::new();
        for (m, pat) in &routes {
            rows_html.push_str(&format!(
                "<tr><td><code>{m}</code></td><td><code>{pat}</code></td></tr>"
            ));
        }

        let html = format!(
            r#"<!DOCTYPE html>
    <html lang="en">
    <head>
    <meta charset="utf-8" />
    <title>Orbita Dev Profiler</title>
    <style>
    body {{ font-family: ui-sans-serif, system-ui, sans-serif; background:#0b0e14; color:#e2e8f0; margin:0; padding:24px; }}
    .wrap {{ max-width:920px; margin:0 auto; }}
    h1 {{ margin:0 0 16px; font-size:22px; color:#fbbf24; }}
    .grid {{ display:grid; grid-template-columns:repeat(4,1fr); gap:12px; margin-bottom:20px; }}
    .card {{ background:#121724; border:1px solid rgba(255,255,255,0.08); border-radius:10px; padding:14px; }}
    .label {{ font-size:12px; color:#94a3b8; }}
    .val {{ font-size:20px; font-weight:700; margin-top:4px; }}
    table {{ width:100%; border-collapse:collapse; background:#121724; border-radius:10px; overflow:hidden; }}
    th, td {{ text-align:left; padding:10px 14px; border-bottom:1px solid rgba(255,255,255,0.06); font-size:13px; }}
    th {{ color:#94a3b8; font-weight:600; }}
    </style>
    </head>
    <body>
    <div class="wrap">
      <h1>Orbita Dev Profiler (v{ver})</h1>
      <div class="grid">
    <div class="card"><div class="label">Database</div><div class="val">{db_driver}</div></div>
    <div class="card"><div class="label">Templates Cached</div><div class="val">{tpl_cached}</div></div>
    <div class="card"><div class="label">Assets Cached</div><div class="val">{asset_cached}</div></div>
    <div class="card"><div class="label">Watch Boot / Statics</div><div class="val">#{boot_id} / {statics_count}</div></div>
      </div>
      <table>
    <thead><tr><th>Method</th><th>Pattern ({route_count} routes)</th></tr></thead>
    <tbody>{rows_html}</tbody>
      </table>
    </div>
    </body>
    </html>"#,
            ver = env!("CARGO_PKG_VERSION"),
            db_driver = crate::runtime::db::DbDialect::from_target(&cfg.database.path).as_str(),
            route_count = routes.len(),
        );
        build_text_response(lua, &html, 200, "text/html; charset=utf-8")
    }
}
