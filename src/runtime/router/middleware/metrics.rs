use super::*;

pub(crate) fn register(lua: &Lua, t: &Table) -> LuaResult<()> {
    // Built-in Prometheus Metrics middleware (`router.metrics({ path = "/metrics" })`)
    t.set(
        "metrics",
        lua.create_function(|lua, opts: Option<Table>| {
            let metrics_path = opts
                .as_ref()
                .and_then(|o| o.get::<String>("path").ok())
                .unwrap_or_else(|| "/metrics".to_string());
            lua.create_async_function(move |lua_owned, (ctx, next): (Table, Function)| {
                let metrics_path = metrics_path.clone();
                async move {
                    let lua = &lua_owned;
                    let path = ctx.raw_get::<String>("path").unwrap_or_default();
                    let method = ctx.raw_get::<String>("method").unwrap_or_default();
                    if method == "GET" && path == metrics_path {
                        let body = crate::runtime::observability::render_prometheus_metrics();
                        return build_text_response(
                            lua,
                            &body,
                            200,
                            "text/plain; version=0.0.4; charset=utf-8",
                        );
                    }
                    next.call_async::<Value>(()).await
                }
            })
        })?,
    )?;
    Ok(())
}
