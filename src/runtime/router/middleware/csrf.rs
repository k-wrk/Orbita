use super::*;

pub(crate) fn register(lua: &Lua, t: &Table) -> LuaResult<()> {
    // Built-in CSRF protection middleware (double-submit cookie)
    t.set(
        "csrf",
        lua.create_function(|lua, opts: Option<Table>| {
            // Path prefixes exempt from the CSRF check. Webhooks and
            // machine-to-machine endpoints authenticate by other means.
            let exempt: Vec<String> = match &opts {
                Some(o) => match o.get::<Table>("exempt") {
                    Ok(t) => {
                        let len = t.raw_len();
                        let mut v = Vec::with_capacity(len);
                        for i in 1..=len {
                            if let Ok(s) = t.raw_get::<String>(i) {
                                v.push(s);
                            }
                        }
                        v
                    }
                    Err(_) => Vec::new(),
                },
                None => Vec::new(),
            };

            lua.create_async_function(move |lua_owned, (ctx, next): (Table, Function)| {
                let exempt = exempt.clone();
                async move {
                    let lua = &lua_owned;
                    let cookies = ctx.get::<Table>("cookies")?;
                    let existing = cookies.get::<String>("ob_csrf").ok();
                    let token = match existing {
                        Some(t) if !t.is_empty() => t,
                        _ => {
                            let new_tok =
                                hex::encode(crate::runtime::stdlib::generate_random_bytes(24));
                            if let Ok(arr) = ctx.get::<Table>("__set_cookies") {
                                let idx = arr.raw_len() + 1;
                                arr.set(
                                    idx,
                                    format!(
                                        "ob_csrf={new_tok}; Path=/; HttpOnly; SameSite=Lax{}",
                                        if default_secure_cookie(&ctx) {
                                            "; Secure"
                                        } else {
                                            ""
                                        }
                                    ),
                                )?;
                            }
                            new_tok
                        }
                    };
                    ctx.set("csrf_token", token.as_str())?;

                    let method = ctx
                        .get::<String>("method")
                        .unwrap_or_else(|_| "GET".to_string());
                    if matches!(method.as_str(), "POST" | "PUT" | "PATCH" | "DELETE") {
                        let path = ctx.get::<String>("path").unwrap_or_default();
                        let exempt_path = exempt.iter().any(|prefix| path.starts_with(prefix));

                        let headers = ctx.get::<Table>("headers")?;

                        // A stateless request authenticates with a bearer token
                        // rather than a cookie, so there is nothing for a
                        // cross-site attacker to ride on. A browser cannot attach
                        // `Authorization` to a cross-origin request without a CORS
                        // preflight, so this exemption is safe.
                        //
                        // The previous rule skipped the check for any request with
                        // `Content-Type: application/json`, matched by substring.
                        // The content type is chosen by the client, and
                        // `text/plain; application/json` is still a "simple
                        // request" that needs no CORS preflight — so the whole
                        // CSRF defence could be skipped.
                        let stateless = headers
                            .get::<String>("authorization")
                            .map(|a| {
                                let a = a.trim();
                                a.len() > 7
                                    && a.get(..7)
                                        .is_some_and(|p| p.eq_ignore_ascii_case("bearer "))
                            })
                            .unwrap_or(false);

                        if !exempt_path && !stateless {
                            // The token may arrive in the `X-CSRF-Token` header or
                            // in the `_csrf` field of a urlencoded or multipart form.
                            let hdr_tok = headers.get::<String>("x-csrf-token").ok();
                            let provided = if let Some(tok) = hdr_tok {
                                tok
                            } else {
                                let content_type =
                                    headers.get::<String>("content-type").unwrap_or_default();
                                let form_tok =
                                    match crate::runtime::router::forms::extract_multipart_boundary(
                                        &content_type,
                                    ) {
                                        // An upload form carries the token as one more part of the body.
                                        Some(boundary) => {
                                            let bytes: Vec<u8> = ctx
                                                .get::<mlua::String>("body")
                                                .map(|b| b.as_bytes().to_vec())
                                                .unwrap_or_default();
                                            crate::runtime::router::forms::parse_multipart(
                                                &bytes, &boundary,
                                            )
                                            .0
                                            .remove("_csrf")
                                        }
                                        None => {
                                            let body =
                                                ctx.get::<String>("body").unwrap_or_default();
                                            parse_form_to_table(lua, &body)?
                                                .get::<String>("_csrf")
                                                .ok()
                                        }
                                    };
                                form_tok.unwrap_or_default()
                            };

                            // Constant-time comparison: the token is a secret, and
                            // the documentation promises this property.
                            let matches_token = crate::runtime::context::constant_time_eq(
                                provided.as_bytes(),
                                token.as_bytes(),
                            );
                            if !matches_token {
                                const HELP: &str = "invalid CSRF token. Send it in the \
                                 'X-CSRF-Token' header or in the '_csrf' field of the form, \
                                 or exempt the route with router.csrf({ exempt = { ... } }).";
                                return error_response(
                                    lua,
                                    &ctx,
                                    403,
                                    Some(HELP),
                                    Some("csrf_token_invalid"),
                                    || {
                                        build_text_response(
                                            lua,
                                            &format!("403 Forbidden: {HELP}"),
                                            403,
                                            "text/plain; charset=utf-8",
                                        )
                                    },
                                );
                            }
                        }
                    }

                    next.call_async::<Value>(()).await
                }
            })
        })?,
    )?;
    Ok(())
}
