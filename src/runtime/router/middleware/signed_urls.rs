use super::*;

pub(crate) fn register(lua: &Lua, t: &Table) -> LuaResult<()> {
    // Signed URLs (HMAC-SHA256 with expiry)
    t.set(
        "signed_url",
        lua.create_function(|_, (path, opts): (String, Table)| {
            let secret = opts.get::<String>("secret").map_err(|_| {
                mlua::Error::RuntimeError("router.signed_url: missing 'secret'".into())
            })?;
            let mut extra = std::collections::BTreeMap::new();
            if let Ok(q) = opts.get::<Table>("query") {
                for pair in q.pairs::<String, Value>() {
                    let (k, v) = pair?;
                    let s = match v {
                        Value::String(s) => s.to_str()?.to_string(),
                        Value::Integer(n) => n.to_string(),
                        Value::Number(n) => n.to_string(),
                        Value::Boolean(b) => b.to_string(),
                        _ => String::new(),
                    };
                    extra.insert(k, s);
                }
            }
            let expires_in = match opts.get::<Value>("expires_in") {
                Ok(Value::String(s)) => {
                    let secs = crate::runtime::context::parse_duration_secs(&s.to_str()?)
                        .map_err(mlua::Error::RuntimeError)?;
                    Some(secs)
                }
                Ok(Value::Integer(n)) if n > 0 => Some(n as u64),
                Ok(Value::Number(n)) if n > 0.0 => Some(n as u64),
                _ => None,
            };
            Ok(crate::runtime::context::create_signed_url(
                &path, &extra, expires_in, &secret,
            ))
        })?,
    )?;

    t.set(
        "verify_signed",
        lua.create_function(|_, (url_or_path, secret): (String, String)| {
            Ok(crate::runtime::context::verify_signed_url(
                &url_or_path,
                &secret,
            ))
        })?,
    )?;

    t.set(
        "require_signed",
        lua.create_function(|lua, secret: String| {
            lua.create_async_function(move |lua_owned, (ctx, next): (Table, Function)| {
                let secret = secret.clone();
                async move {
                    let lua = &lua_owned;
                    let p = ctx
                        .get::<String>("raw_path")
                        .or_else(|_| ctx.get::<String>("path"))
                        .unwrap_or_default();
                    let qs = ctx.get::<String>("query_string").unwrap_or_default();
                    let full_url = if p.contains('?') || qs.is_empty() {
                        p
                    } else {
                        format!("{p}?{qs}")
                    };
                    if !crate::runtime::context::verify_signed_url(&full_url, &secret) {
                        // Signed URLs are fetched by browsers and API clients alike: always problem+json.
                        return build_problem_response(
                            lua,
                            &ctx,
                            403,
                            Some("The signature is missing, invalid or expired."),
                            Some("invalid_or_expired_signature"),
                            serde_json::Map::new(),
                        );
                    }
                    next.call_async::<Value>(()).await
                }
            })
        })?,
    )?;
    Ok(())
}
