use super::*;

/// The supported language that best matches an `Accept-Language` header: the highest `q` first, an exact tag before
/// the same language with another region (`pt` or `pt-PT` choose `pt-BR` when that is what the app has).
pub(crate) fn negotiate(accept: &str, supported: &[String]) -> Option<String> {
    let mut wanted: Vec<(f32, usize, String)> = accept
        .split(',')
        .enumerate()
        .filter_map(|(i, part)| {
            let mut it = part.split(';');
            let tag = it.next()?.trim().to_string();
            if tag.is_empty() || tag == "*" {
                return None;
            }
            let q = it
                .find_map(|p| p.trim().strip_prefix("q="))
                .and_then(|q| q.trim().parse::<f32>().ok())
                .unwrap_or(1.0);
            (q > 0.0).then_some((q, i, tag))
        })
        .collect();
    wanted.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    for (_, _, tag) in &wanted {
        if let Some(hit) = supported.iter().find(|s| s.eq_ignore_ascii_case(tag)) {
            return Some(hit.clone());
        }
        let language = tag.split(['-', '_']).next().unwrap_or(tag);
        if let Some(hit) = supported.iter().find(|s| {
            s.split(['-', '_'])
                .next()
                .unwrap_or(s)
                .eq_ignore_ascii_case(language)
        }) {
            return Some(hit.clone());
        }
    }
    None
}

fn cookie_value(header: &str, name: &str) -> Option<String> {
    header.split(';').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        (k.trim() == name).then(|| v.trim().to_string())
    })
}

pub(crate) fn register(lua: &Lua, t: &Table) -> LuaResult<()> {
    // `router.locale({ supported = { "en", "pt-BR" }, default = "en", query = "lang", cookie = "lang" })`:
    // sets `ctx.locale` for the request, from `?lang=`, then the cookie, then `Accept-Language`, then the default.
    // Templates call `t("text")` and `ctx:validate` writes its messages in that language.
    t.set(
        "locale",
        lua.create_function(|lua, opts: Table| {
            let supported: Vec<String> = opts
                .get::<Table>("supported")
                .map_err(|_| {
                    mlua::Error::RuntimeError(
                        "router.locale: `supported` is required, e.g. { supported = { \"en\", \"pt-BR\" } }".into(),
                    )
                })?
                .sequence_values::<String>()
                .collect::<LuaResult<_>>()?;
            if supported.is_empty() {
                return Err(mlua::Error::RuntimeError(
                    "router.locale: `supported` must name at least one language".into(),
                ));
            }
            let default = opts
                .get::<Option<String>>("default")?
                .unwrap_or_else(|| supported[0].clone());
            let query = opts
                .get::<Option<String>>("query")?
                .unwrap_or_else(|| "lang".into());
            let cookie = opts
                .get::<Option<String>>("cookie")?
                .unwrap_or_else(|| "lang".into());
            lua.create_async_function(move |lua_owned, (ctx, next): (Table, Function)| {
                let (supported, default, query, cookie) =
                    (supported.clone(), default.clone(), query.clone(), cookie.clone());
                async move {
                    let lua = &lua_owned;
                    let exact = |v: &str| supported.iter().find(|s| s.eq_ignore_ascii_case(v)).cloned();
                    let from_query = ctx
                        .get::<Table>("query")
                        .ok()
                        .and_then(|q| q.get::<String>(query.as_str()).ok())
                        .and_then(|v| exact(&v));
                    let headers = ctx.get::<Table>("headers").ok();
                    let from_cookie = headers
                        .as_ref()
                        .and_then(|h| h.get::<String>("cookie").ok())
                        .and_then(|c| cookie_value(&c, &cookie))
                        .and_then(|v| exact(&v));
                    let from_header = headers
                        .as_ref()
                        .and_then(|h| h.get::<String>("accept-language").ok())
                        .and_then(|a| negotiate(&a, &supported));
                    let chosen = from_query
                        .clone()
                        .or(from_cookie)
                        .or(from_header)
                        .unwrap_or_else(|| default.clone());
                    ctx.set("locale", chosen.as_str())?;
                    let res = next.call_async::<Value>(()).await?;
                    // A language picked with `?lang=` is remembered.
                    if let (Some(picked), Value::Table(tbl)) = (from_query, &res) {
                        let hdrs = ensure_response_headers(lua, tbl)?;
                        hdrs.set(
                            "Set-Cookie",
                            format!("{cookie}={picked}; Path=/; Max-Age=31536000; SameSite=Lax"),
                        )?;
                    }
                    Ok(res)
                }
            })
        })?,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::negotiate;

    fn s(list: &[&str]) -> Vec<String> {
        list.iter().map(|v| v.to_string()).collect()
    }

    #[test]
    fn the_best_supported_language_wins() {
        let have = s(&["en", "pt-BR", "es"]);
        assert_eq!(
            negotiate("pt-BR,pt;q=0.9,en;q=0.8", &have).as_deref(),
            Some("pt-BR")
        );
        assert_eq!(negotiate("pt-PT,en;q=0.5", &have).as_deref(), Some("pt-BR"));
        assert_eq!(
            negotiate("fr;q=0.9, es;q=0.8, en;q=0.1", &have).as_deref(),
            Some("es")
        );
        assert_eq!(negotiate("de,fr", &have), None);
        assert_eq!(negotiate("*", &have), None);
        assert_eq!(negotiate("pt;q=0, en", &have).as_deref(), Some("en"));
    }
}
