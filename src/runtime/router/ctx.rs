use super::*;

// ============================================================================
// Request context (ctx) & Laravel-style validation
// ============================================================================

/// Builds and caches a single shared metatable (`__index = ctx_methods`) per Lua VM,
/// avoiding 12+ Rust closure allocations and 4x body cloning on every HTTP request.
pub(super) fn get_or_init_ctx_metatable(lua: &Lua) -> LuaResult<Table> {
    const REG_KEY: &str = "__orb_ctx_methods_mt";
    if let Ok(mt) = lua.named_registry_value::<Table>(REG_KEY) {
        return Ok(mt);
    }

    let methods = lua.create_table_with_capacity(0, 16)?;

    add_flash_and_cookie_methods(lua, &methods)?;
    add_body_methods(lua, &methods)?;
    add_response_methods(lua, &methods)?;
    add_partial_method(lua, &methods)?;
    upload::add_upload_method(lua, &methods)?;

    let mt = lua.create_table_with_capacity(0, 1)?;
    mt.raw_set("__index", methods)?;
    lua.set_named_registry_value(REG_KEY, mt.clone())?;
    Ok(mt)
}

fn add_flash_and_cookie_methods(lua: &Lua, methods: &Table) -> LuaResult<()> {
    // ctx:flash(kind, message)
    methods.raw_set(
        "flash",
        lua.create_function(|_, (this, kind, message): (Table, String, String)| {
            let mut map = serde_json::Map::new();
            map.insert(kind, serde_json::Value::String(message));
            let json = serde_json::Value::Object(map).to_string();
            let encoded = url_encode(&json);
            let cookie = format!(
                "ob_flash={encoded}; Path=/; Max-Age=60; HttpOnly; SameSite=Lax{}",
                if default_secure_cookie(&this) {
                    "; Secure"
                } else {
                    ""
                }
            );
            if let Ok(arr) = this.raw_get::<Table>("__set_cookies") {
                let mut replaced = false;
                let len = arr.raw_len();
                for i in 1..=len {
                    if let Ok(existing) = arr.raw_get::<String>(i)
                        && existing.starts_with("ob_flash=")
                    {
                        arr.raw_set(i, cookie.clone())?;
                        replaced = true;
                        break;
                    }
                }
                if !replaced {
                    arr.raw_set(len + 1, cookie)?;
                }
            }
            Ok(())
        })?,
    )?;

    // ctx:set_cookie(name, value, opts?)
    methods.raw_set(
        "set_cookie",
        lua.create_function(
            |_, (this, name, value, opts): (Table, String, String, Option<Table>)| {
                // A cookie name or value carrying `;`, `,` or whitespace can
                // inject extra cookie attributes (or a second cookie) — the
                // classic cookie-injection vector.
                let name = sanitize_cookie_part(&name, "name")?;
                let value = sanitize_cookie_part(&value, "value")?;
                let mut parts = vec![format!("{name}={value}")];
                let path = opts
                    .as_ref()
                    .and_then(|o| o.get::<String>("path").ok())
                    .unwrap_or_else(|| "/".to_string());
                let path = sanitize_cookie_part(&path, "path")?;
                parts.push(format!("Path={path}"));

                let http_only = opts
                    .as_ref()
                    .and_then(|o| o.get::<bool>("http_only").ok())
                    .unwrap_or(true);
                if http_only {
                    parts.push("HttpOnly".to_string());
                }

                let same_site = opts
                    .as_ref()
                    .and_then(|o| o.get::<String>("same_site").ok())
                    .unwrap_or_else(|| "Lax".to_string());
                let same_site = sanitize_cookie_part(&same_site, "same_site")?;
                parts.push(format!("SameSite={same_site}"));

                if let Some(ref o) = opts
                    && let Ok(max_age) = o.get::<i64>("max_age")
                {
                    parts.push(format!("Max-Age={max_age}"));
                }

                // `Secure` by default (except on loopback). A session cookie
                // sent in cleartext is trivially intercepted.
                let secure = opts
                    .as_ref()
                    .and_then(|o| o.get::<bool>("secure").ok())
                    .unwrap_or_else(|| default_secure_cookie(&this));
                if secure {
                    parts.push("Secure".to_string());
                }

                if let Ok(arr) = this.raw_get::<Table>("__set_cookies") {
                    let next_idx = arr.raw_len() + 1;
                    arr.raw_set(next_idx, parts.join("; "))?;
                }
                Ok(())
            },
        )?,
    )?;

    // ctx:clear_cookie(name, path?)
    methods.raw_set(
        "clear_cookie",
        lua.create_function(|_, (this, name, path): (Table, String, Option<String>)| {
            let name = sanitize_cookie_part(&name, "name")?;
            let p = sanitize_cookie_part(&path.unwrap_or_else(|| "/".to_string()), "path")?;
            let secure = if default_secure_cookie(&this) {
                "; Secure"
            } else {
                ""
            };
            let cookie = format!("{name}=; Path={p}; Max-Age=0; HttpOnly; SameSite=Lax{secure}");
            if let Ok(arr) = this.raw_get::<Table>("__set_cookies") {
                let next_idx = arr.raw_len() + 1;
                arr.raw_set(next_idx, cookie)?;
            }
            Ok(())
        })?,
    )?;
    Ok(())
}

fn add_body_methods(lua: &Lua, methods: &Table) -> LuaResult<()> {
    // ctx:form() — lazy body parse
    methods.raw_set(
        "form",
        lua.create_function(|lua, this: Table| {
            let raw_ct = this
                .raw_get::<Table>("headers")
                .ok()
                .and_then(|h| h.get::<String>("content-type").ok())
                .unwrap_or_default();
            let body_str = this.raw_get::<mlua::String>("body").ok();
            let bytes: Vec<u8> = body_str.map(|s| s.as_bytes().to_vec()).unwrap_or_default();
            if let Some(boundary) = extract_multipart_boundary(&raw_ct) {
                let (fields, _files) = parse_multipart(&bytes, &boundary);
                let tbl = lua.create_table_with_capacity(0, fields.len())?;
                for (k, v) in fields {
                    tbl.raw_set(k, v)?;
                }
                return Ok(tbl);
            }
            let s = String::from_utf8_lossy(&bytes);
            parse_form_to_table(lua, &s)
        })?,
    )?;

    // ctx:files() — lazy multipart file extraction
    methods.raw_set(
        "files",
        lua.create_function(|lua, this: Table| {
            let raw_ct = this
                .raw_get::<Table>("headers")
                .ok()
                .and_then(|h| h.get::<String>("content-type").ok())
                .unwrap_or_default();
            let tbl = lua.create_table()?;
            if let Some(boundary) = extract_multipart_boundary(&raw_ct) {
                let bytes: Vec<u8> = this
                    .raw_get::<mlua::String>("body")
                    .ok()
                    .map(|s| s.as_bytes().to_vec())
                    .unwrap_or_default();
                let (_fields, files) = parse_multipart(&bytes, &boundary);
                for (field, file) in files {
                    let f = lua.create_table_with_capacity(0, 4)?;
                    f.raw_set("filename", file.filename)?;
                    f.raw_set("content_type", file.content_type)?;
                    f.raw_set("size", file.data.len())?;
                    f.raw_set("data", lua.create_string(&file.data)?)?;
                    tbl.raw_set(field, f)?;
                }
            }
            Ok(tbl)
        })?,
    )?;

    // ctx:json_body() -> (val, err) — lazy zero-copy slice parse from Lua string!
    methods.raw_set(
        "json_body",
        lua.create_function(|lua, this: Table| {
            let Ok(body_lua) = this.raw_get::<mlua::String>("body") else {
                return Ok(MultiValue::from_vec(vec![
                    Value::Nil,
                    Value::String(lua.create_string("empty body")?),
                ]));
            };
            let bytes = body_lua.as_bytes();
            if bytes.iter().all(|b| b.is_ascii_whitespace()) {
                return Ok(MultiValue::from_vec(vec![
                    Value::Nil,
                    Value::String(lua.create_string("empty body")?),
                ]));
            }
            match serde_json::from_slice::<serde_json::Value>(&bytes) {
                Ok(v) => Ok(MultiValue::from_vec(vec![lua.to_value(&v)?, Value::Nil])),
                Err(e) => Ok(MultiValue::from_vec(vec![
                    Value::Nil,
                    Value::String(lua.create_string(e.to_string())?),
                ])),
            }
        })?,
    )?;

    // ctx:validate(rules, messages?) -> (data, errors, codes) — lazy body parse
    methods.raw_set(
        "validate",
        lua.create_function(
            |lua, (this, rules, messages): (Table, Table, Option<Table>)| {
                let method = this.raw_get::<String>("method").unwrap_or_default();
                let ct = this
                    .raw_get::<Table>("headers")
                    .ok()
                    .and_then(|h| h.get::<String>("content-type").ok())
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                let input_tbl = if ct.contains("application/json") {
                    let body_lua = this.raw_get::<mlua::String>("body").ok();
                    match body_lua.as_ref().and_then(|s| {
                        serde_json::from_slice::<serde_json::Value>(&s.as_bytes()).ok()
                    }) {
                        Some(serde_json::Value::Object(map)) => {
                            let t = lua.create_table_with_capacity(0, map.len())?;
                            for (k, v) in map {
                                t.raw_set(k, lua.to_value(&v)?)?;
                            }
                            t
                        }
                        _ => lua.create_table()?,
                    }
                } else if matches!(method.as_str(), "POST" | "PUT" | "PATCH") {
                    let s = this
                        .raw_get::<mlua::String>("body")
                        .ok()
                        .map(|b| String::from_utf8_lossy(&b.as_bytes()).into_owned())
                        .unwrap_or_default();
                    parse_form_to_table(lua, &s)?
                } else {
                    this.raw_get::<Table>("query")
                        .unwrap_or_else(|_| lua.create_table().unwrap())
                };

                // `ctx.locale` (set by `router.locale`) picks the language of the messages for this request.
                let locale = this.get::<Option<String>>("locale").ok().flatten();
                validate_input(
                    lua,
                    &input_tbl,
                    &rules,
                    messages.as_ref(),
                    locale.as_deref().filter(|l| !l.is_empty()),
                )
            },
        )?,
    )?;
    Ok(())
}

/// `ctx:render_partial("name")`: the page answers with only its `data-live="name"` block, the same
/// thing `?partial=name` asks for.
fn add_partial_method(lua: &Lua, methods: &Table) -> LuaResult<()> {
    methods.raw_set(
        "render_partial",
        lua.create_function(|_, (this, name): (Table, String)| {
            this.raw_set("__partial", name)?;
            Ok(())
        })?,
    )
}

fn add_response_methods(lua: &Lua, methods: &Table) -> LuaResult<()> {
    // Fluent response helpers on ctx
    methods.raw_set(
        "html",
        lua.create_function(|lua, (_self, val, status): (Value, Value, Option<u16>)| {
            build_html_response(lua, val, status.unwrap_or(200))
        })?,
    )?;
    methods.raw_set(
        "json",
        lua.create_function(|lua, (_self, val, status): (Value, Value, Option<u16>)| {
            build_json_response(lua, val, status.unwrap_or(200))
        })?,
    )?;
    // ctx:problem(status, detail?, { code = "...", type = "...", title = "...", ...extensions })
    // answers with an RFC 7807 problem+json document, the same shape the framework uses.
    methods.raw_set(
        "problem",
        lua.create_function(
            |lua, (this, status, detail, opts): (Table, u16, Option<String>, Option<Table>)| {
                let mut extras: serde_json::Map<String, serde_json::Value> = match opts {
                    Some(t) => match lua.from_value(Value::Table(t))? {
                        serde_json::Value::Object(m) => m,
                        _ => serde_json::Map::new(),
                    },
                    None => serde_json::Map::new(),
                };
                let code = match extras.remove("code") {
                    Some(serde_json::Value::String(s)) => Some(s),
                    _ => None,
                };
                let type_override = extras.remove("type");
                let title_override = extras.remove("title");
                let path = this.get::<String>("path").unwrap_or_default();
                add_request_id(&this, &mut extras);
                let mut doc = crate::runtime::problem::body(
                    status,
                    detail.as_deref(),
                    Some(&path),
                    code.as_deref(),
                    extras,
                );
                if let serde_json::Value::Object(m) = &mut doc {
                    if let Some(t @ serde_json::Value::String(_)) = type_override {
                        m.insert("type".into(), t);
                    }
                    if let Some(t @ serde_json::Value::String(_)) = title_override {
                        m.insert("title".into(), t);
                    }
                }
                build_text_response(
                    lua,
                    &doc.to_string(),
                    status,
                    crate::runtime::problem::CONTENT_TYPE,
                )
            },
        )?,
    )?;
    methods.raw_set(
        "json_raw",
        lua.create_function(
            |lua, (_self, raw, status): (Value, mlua::String, Option<u16>)| {
                build_json_raw_response(lua, raw, status.unwrap_or(200))
            },
        )?,
    )?;
    methods.raw_set(
        "sse",
        lua.create_function(
            |lua, (_self, events, opts): (Value, Value, Option<Table>)| {
                build_sse_response(lua, events, opts)
            },
        )?,
    )?;
    methods.raw_set(
        "redirect",
        lua.create_function(
            |lua, (this, loc, status, opts): (Table, String, Option<u16>, Option<Table>)| {
                let allow_external = opts
                    .as_ref()
                    .and_then(|o| o.get::<bool>("allow_external").ok())
                    .unwrap_or(false);
                let host = request_host_of(&this);
                build_redirect_response_with(
                    lua,
                    &loc,
                    status.unwrap_or(302),
                    allow_external,
                    host.as_deref(),
                )
            },
        )?,
    )?;
    methods.raw_set(
        "text",
        lua.create_function(
            |lua, (_self, body, status, ct): (Value, String, Option<u16>, Option<String>)| {
                build_text_response(
                    lua,
                    &body,
                    status.unwrap_or(200),
                    ct.as_deref().unwrap_or("text/plain; charset=utf-8"),
                )
            },
        )?,
    )?;
    methods.raw_set(
        "not_found",
        lua.create_function(|lua, (_self, body): (Value, Option<String>)| {
            build_not_found_marker(lua, body)
        })?,
    )?;
    methods.raw_set(
        "status",
        lua.create_function(|lua, (_self, code, body): (Value, u16, Option<String>)| {
            build_text_response(
                lua,
                body.as_deref().unwrap_or(""),
                code,
                "text/plain; charset=utf-8",
            )
        })?,
    )?;
    Ok(())
}

pub(super) fn build_request_ctx(
    lua: &Lua,
    req: &Table,
    method: &str,
    raw_path: &str,
    decoded_path: &str,
) -> LuaResult<Table> {
    let ctx = lua.create_table_with_capacity(0, 12)?;
    ctx.set_metatable(Some(get_or_init_ctx_metatable(lua)?));

    ctx.raw_set("method", method)?;
    ctx.raw_set("path", decoded_path)?;
    ctx.raw_set("raw_path", raw_path)?;

    let query_string = req.raw_get::<String>("query_string").unwrap_or_default();
    ctx.raw_set("query_string", query_string)?;

    // URL-decoded query table
    let decoded_query = lua.create_table()?;
    if let Ok(q) = req.raw_get::<Table>("query") {
        for pair in q.pairs::<String, String>() {
            let (k, v) = pair?;
            decoded_query.raw_set(url_decode(&k), url_decode(&v))?;
        }
    }
    ctx.raw_set("query", decoded_query)?;

    let headers = match req.raw_get::<Table>("headers") {
        Ok(h) => h,
        Err(_) => lua.create_table()?,
    };
    let raw_cookie = headers.raw_get::<String>("cookie").unwrap_or_default();

    // Request id (client-supplied `X-Request-Id` when acceptable) and trace context. Both go to
    // `ob:context`, so every `ob:log` line written while this request runs carries them.
    let header_value = |name: &str| -> Option<String> {
        headers.raw_get::<String>(name).ok().or_else(|| {
            headers
                .pairs::<String, String>()
                .flatten()
                .find_map(|(k, v)| k.eq_ignore_ascii_case(name).then_some(v))
        })
    };
    let request_id = crate::runtime::request_id::resolve(header_value("x-request-id").as_deref());
    crate::runtime::context::set_context_value(
        "request_id".into(),
        serde_json::Value::String(request_id.clone()),
    );
    match header_value("traceparent")
        .as_deref()
        .and_then(crate::runtime::request_id::trace_id)
    {
        Some(trace) => crate::runtime::context::set_context_value(
            "trace_id".into(),
            serde_json::Value::String(trace),
        ),
        None => crate::runtime::context::forget_context_value("trace_id"),
    }
    ctx.raw_set("request_id", request_id)?;
    ctx.raw_set("headers", headers)?;

    // Parse `Cookie` header into `ctx.cookies` table (skip when empty)
    let cookies_tbl = lua.create_table()?;
    let set_cookies_tbl = lua.create_table()?;
    let flash_tbl = lua.create_table()?;
    if !raw_cookie.is_empty() {
        for part in raw_cookie.split(';') {
            let trimmed = part.trim();
            if let Some((k, v)) = trimmed.split_once('=') {
                cookies_tbl.raw_set(k.trim(), v.trim())?;
            }
        }
        if let Ok(raw_flash) = cookies_tbl.raw_get::<String>("ob_flash")
            && !raw_flash.is_empty()
        {
            let decoded = url_decode(&raw_flash);
            if let Ok(serde_json::Value::Object(map)) =
                serde_json::from_str::<serde_json::Value>(&decoded)
            {
                for (k, v) in map {
                    if let Some(s) = v.as_str() {
                        flash_tbl.raw_set(k, s)?;
                    }
                }
            }
            set_cookies_tbl.raw_set(1, "ob_flash=; Path=/; Max-Age=0; HttpOnly; SameSite=Lax")?;
        }
    }
    ctx.raw_set("cookies", cookies_tbl)?;
    ctx.raw_set("flash_messages", flash_tbl)?;
    ctx.raw_set("__set_cookies", set_cookies_tbl)?;

    // Pass body Lua string directly (zero copy until form/files/json_body/validate is called!)
    let body_val = req
        .raw_get::<Value>("body")
        .unwrap_or_else(|_| Value::String(lua.create_string("").unwrap()));
    ctx.raw_set("body", body_val)?;
    ctx.raw_set(
        "remote_addr",
        req.raw_get::<String>("remote_addr")
            .unwrap_or_else(|_| "127.0.0.1".to_string()),
    )?;
    ctx.raw_set("params", lua.create_table()?)?;

    Ok(ctx)
}

pub(super) fn set_ctx_params(
    lua: &Lua,
    ctx: &Table,
    params: &HashMap<String, String>,
) -> LuaResult<()> {
    let tbl = lua.create_table()?;
    for (k, v) in params {
        tbl.set(k.as_str(), v.as_str())?;
    }
    ctx.set("params", tbl)?;
    Ok(())
}

pub(super) fn extract_request_header(req: &Table, lower_name: &str) -> Option<String> {
    let hdrs = req.get::<Table>("headers").ok()?;
    for pair in hdrs.pairs::<String, String>().flatten() {
        if pair.0.to_ascii_lowercase() == lower_name {
            return Some(pair.1);
        }
    }
    None
}
