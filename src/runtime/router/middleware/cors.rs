use super::*;

pub(crate) fn register(lua: &Lua, t: &Table) -> LuaResult<()> {
    // Built-in CORS middleware (OPTIONS preflight + explicit headers)
    t.set(
        "cors",
        lua.create_function(|lua, opts: Option<Table>| {
            // Reject unknown options: a misspelt option must be an error, never a
            // silently permissive default (audit class D-01).
            const KNOWN: &[&str] = &[
                "origin",
                "origins",
                "methods",
                "headers",
                "credentials",
                "path_prefix",
            ];
            if let Some(o) = opts.as_ref() {
                for pair in o.pairs::<Value, Value>() {
                    if let (Value::String(k), _) = pair? {
                        let k = k.to_string_lossy();
                        if !KNOWN.contains(&k.as_str()) {
                            return Err(mlua::Error::RuntimeError(format!(
                                "router.cors: unknown option '{k}' (known: {})",
                                KNOWN.join(", ")
                            )));
                        }
                    }
                }
            }
            // String ("a, b") or list ({ "a", "b" }).
            let list_or_string = |o: &Table, key: &str| -> LuaResult<Option<Vec<String>>> {
                match o.get::<Value>(key)? {
                    Value::Nil => Ok(None),
                    Value::String(s) => Ok(Some(vec![s.to_str()?.to_string()])),
                    Value::Table(t) => {
                        let mut v = Vec::new();
                        for item in t.sequence_values::<String>() {
                            v.push(item?);
                        }
                        Ok(Some(v))
                    }
                    _ => Err(mlua::Error::RuntimeError(format!(
                        "router.cors: option '{key}' must be a string or a list of strings"
                    ))),
                }
            };
            let mut origin = "*".to_string();
            let mut allowed_origins: Option<Vec<String>> = None;
            let mut methods = "GET, POST, PUT, PATCH, DELETE, OPTIONS".to_string();
            let mut allow_headers = "Content-Type, Authorization, X-CSRF-Token".to_string();
            if let Some(o) = opts.as_ref() {
                if let Some(v) = list_or_string(o, "origin")? {
                    origin = v.join(", ");
                }
                if let Some(v) = list_or_string(o, "origins")? {
                    allowed_origins = Some(v);
                }
                if let Some(v) = list_or_string(o, "methods")? {
                    methods = v.join(", ");
                }
                if let Some(v) = list_or_string(o, "headers")? {
                    allow_headers = v.join(", ");
                }
            }
            let credentials = opts
                .as_ref()
                .and_then(|o| o.get::<bool>("credentials").ok())
                .unwrap_or(false);
            let path_prefix = opts
                .as_ref()
                .and_then(|o| o.get::<String>("path_prefix").ok());

            let wildcard_origin = match &allowed_origins {
                None => origin == "*",
                Some(list) => list.iter().any(|o| o == "*"),
            };
            if credentials && wildcard_origin {
                return Err(mlua::Error::RuntimeError(
                    "router.cors: credentials=true cannot be combined with origin='*'".into(),
                ));
            }

            lua.create_async_function(move |lua_owned, (ctx, next): (Table, Function)| {
                let origin = origin.clone();
                let allowed_origins = allowed_origins.clone();
                let methods = methods.clone();
                let allow_headers = allow_headers.clone();
                let path_prefix = path_prefix.clone();
                async move {
                    let lua = &lua_owned;
                    let method = ctx.get::<String>("method").unwrap_or_default();
                    let path = ctx.get::<String>("path").unwrap_or_default();

                    if let Some(ref prefix) = path_prefix
                        && !path.starts_with(prefix.as_str())
                    {
                        return next.call_async::<Value>(()).await;
                    }

                    // With an `origins` allowlist the request Origin is echoed only when listed.
                    // An explicitly empty `origins = {}` fails closed (allows no origin).
                    let allow_origin: Option<String> = match &allowed_origins {
                        None => Some(origin.clone()),
                        Some(list) => {
                            let req_origin = ctx
                                .get::<Table>("headers")
                                .ok()
                                .and_then(|h| h.get::<String>("origin").ok())
                                .unwrap_or_default();
                            list.iter()
                                .find(|o| **o == req_origin || o.as_str() == "*")
                                .map(|o| {
                                    if o == "*" {
                                        "*".to_string()
                                    } else {
                                        req_origin.clone()
                                    }
                                })
                        }
                    };

                    let append_vary_origin = |hdrs: &Table| -> LuaResult<()> {
                        match hdrs.get::<Option<String>>("Vary").ok().flatten() {
                            Some(existing) if !existing.is_empty() => {
                                if !existing
                                    .split(',')
                                    .any(|p| p.trim().eq_ignore_ascii_case("origin"))
                                {
                                    hdrs.set("Vary", format!("{existing}, Origin"))?;
                                }
                            }
                            _ => {
                                hdrs.set("Vary", "Origin")?;
                            }
                        }
                        Ok(())
                    };

                    if method == "OPTIONS" {
                        let resp = build_text_response(lua, "", 204, "text/plain; charset=utf-8")?;
                        if let Value::Table(ref tbl) = resp {
                            let hdrs = ensure_response_headers(lua, tbl)?;
                            if let Some(ref ao) = allow_origin {
                                hdrs.set("Access-Control-Allow-Origin", ao.as_str())?;
                            }
                            hdrs.set("Access-Control-Allow-Methods", methods.as_str())?;
                            hdrs.set("Access-Control-Allow-Headers", allow_headers.as_str())?;
                            if credentials && allow_origin.is_some() {
                                hdrs.set("Access-Control-Allow-Credentials", "true")?;
                            }
                            append_vary_origin(&hdrs)?;
                        }
                        return Ok(resp);
                    }

                    let res = next.call_async::<Value>(()).await?;
                    if let Value::Table(ref tbl) = res {
                        let hdrs = ensure_response_headers(lua, tbl)?;
                        if let Some(ref ao) = allow_origin {
                            hdrs.set("Access-Control-Allow-Origin", ao.as_str())?;
                        }
                        if credentials && allow_origin.is_some() {
                            hdrs.set("Access-Control-Allow-Credentials", "true")?;
                        }
                        append_vary_origin(&hdrs)?;
                    }
                    Ok(res)
                }
            })
        })?,
    )?;
    Ok(())
}
