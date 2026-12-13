use super::*;

pub(crate) fn register(lua: &Lua, t: &Table) -> LuaResult<()> {
    // Built-in Security Headers middleware (OWASP defaults)
    t.set(
        "security_headers",
        lua.create_function(|lua, opts: Option<Table>| {
            let csp = opts.as_ref().and_then(|o| o.get::<String>("csp").ok());
            let hsts = opts
                .as_ref()
                .and_then(|o| o.get::<bool>("hsts").ok())
                .unwrap_or(false);
            let frame_opts = opts
                .as_ref()
                .and_then(|o| o.get::<String>("frame_options").ok())
                .unwrap_or_else(|| "DENY".to_string());

            lua.create_async_function(move |lua_owned, (_ctx, next): (Table, Function)| {
                let frame_opts = frame_opts.clone();
                let csp = csp.clone();
                async move {
                    let lua = &lua_owned;
                    let res = next.call_async::<Value>(()).await?;
                    if let Value::Table(ref tbl) = res {
                        let hdrs = ensure_response_headers(lua, tbl)?;
                        let _ = hdrs.set("X-Content-Type-Options", "nosniff");
                        let _ = hdrs.set("X-Frame-Options", frame_opts.as_str());
                        let _ = hdrs.set("Referrer-Policy", "strict-origin-when-cross-origin");
                        let _ = hdrs.set("X-XSS-Protection", "0");
                        if hsts {
                            let _ = hdrs.set(
                                "Strict-Transport-Security",
                                "max-age=31536000; includeSubDomains",
                            );
                        }
                        if let Some(ref policy) = csp {
                            let _ = hdrs.set("Content-Security-Policy", policy.as_str());
                        }
                    }
                    Ok(res)
                }
            })
        })?,
    )?;
    Ok(())
}
