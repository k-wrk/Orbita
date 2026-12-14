use super::*;

// ============================================================================
// Response builders
// ============================================================================

pub(super) fn build_html_response(lua: &Lua, val: Value, status: u16) -> LuaResult<Value> {
    let mut html = match val {
        Value::String(s) => s.to_str()?.to_string(),
        other => render_vnode(&other)?,
    };
    let trimmed = html.trim_start();
    if trimmed.len() >= 5 && trimmed[..5].eq_ignore_ascii_case("<html") {
        html = format!("<!DOCTYPE html>{html}");
    }
    // In `--watch` mode, automatically injects the Live Reload client before `</body>`
    if crate::watch::watch_boot_id() > 0
        && html.contains("</body>")
        && !html.contains("/__orbita/client.js")
    {
        html = html.replacen(
            "</body>",
            "<script src=\"/__orbita/client.js\" defer></script></body>",
            1,
        );
    }
    let resp = lua.create_table()?;
    resp.set("__orb_response", true)?;
    resp.set("status", status)?;
    let hdrs = lua.create_table()?;
    hdrs.set("Content-Type", "text/html; charset=utf-8")?;
    resp.set("headers", hdrs)?;
    resp.set("body", html)?;
    Ok(Value::Table(resp))
}

pub(super) fn build_orbita_client_js() -> String {
    let boot = crate::watch::watch_boot_id();
    format!(
        r#"// Orbita client micro-runtime (Live Reload + declarative actions)
(() => {{
  const INITIAL_BOOT = "{boot}";
  // The CSRF token, published by the page in a <meta> tag. It is exposed as
  // a global binding so inline scripts and Islands can use it directly:
  //     fetch(url, {{ method: "POST", headers: {{ ["X-CSRF-Token"]: csrfToken }} }})
  const csrfToken = document.querySelector('meta[name="csrf-token"]')?.content || "";
  if (INITIAL_BOOT !== "0") {{
    let down = false;
    // A hidden tab (another tab in front, a minimised window) does not poll: it checks once when it
    // comes back, so it still reloads if the server restarted meanwhile.
    const check = async () => {{
      try {{
        const res = await fetch("/__orbita/live", {{ cache: "no-store" }});
        if (!res.ok) return;
        const id = (await res.text()).trim();
        if (down || (id && id !== "0" && id !== INITIAL_BOOT)) {{
          window.location.reload();
        }}
      }} catch {{
        down = true;
      }}
    }};
    setInterval(() => {{
      if (!document.hidden) check();
    }}, 400);
    document.addEventListener("visibilitychange", () => {{
      if (!document.hidden) check();
    }});
  }}

  document.addEventListener("click", async (e) => {{
    const el = e.target.closest("[data-ob-post], [data-ob-delete]");
    if (!el) return;
    e.preventDefault();
    const isDelete = el.hasAttribute("data-ob-delete");
    const url = el.getAttribute(isDelete ? "data-ob-delete" : "data-ob-post");
    if (!url) return;
    const res = await fetch(url, {{
      method: isDelete ? "DELETE" : "POST",
      headers: csrfToken ? {{ ["X-CSRF-Token"]: csrfToken }} : {{}},
    }});
    if (res.ok || res.redirected) {{
      window.location.reload();
    }}
  }});
}})();
"#
    )
}

pub(super) fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub(super) fn build_json_response(lua: &Lua, val: Value, status: u16) -> LuaResult<Value> {
    let encoded = serde_json::to_string(&val)
        .map_err(|e| mlua::Error::RuntimeError(format!("router.json: {e}")))?;
    let resp = lua.create_table_with_capacity(0, 4)?;
    resp.raw_set("__orb_response", true)?;
    resp.raw_set("status", status)?;
    let hdrs = lua.create_table_with_capacity(0, 1)?;
    hdrs.raw_set("Content-Type", "application/json; charset=utf-8")?;
    resp.raw_set("headers", hdrs)?;
    resp.raw_set("body", encoded)?;
    Ok(Value::Table(resp))
}

pub(super) fn build_json_raw_response(
    lua: &Lua,
    raw: mlua::String,
    status: u16,
) -> LuaResult<Value> {
    let resp = lua.create_table_with_capacity(0, 4)?;
    resp.raw_set("__orb_response", true)?;
    resp.raw_set("status", status)?;
    let hdrs = lua.create_table_with_capacity(0, 1)?;
    hdrs.raw_set("Content-Type", "application/json; charset=utf-8")?;
    resp.raw_set("headers", hdrs)?;
    resp.raw_set("body", raw)?;
    Ok(Value::Table(resp))
}

pub(super) fn build_sse_response(
    lua: &Lua,
    events: Value,
    opts: Option<Table>,
) -> LuaResult<Value> {
    let keep_alive = opts
        .as_ref()
        .and_then(|o| o.get::<u64>("keep_alive").ok())
        .unwrap_or(15);

    if let Value::Function(producer) = events {
        let resp = lua.create_table_with_capacity(0, 6)?;
        resp.raw_set("__orb_response", true)?;
        resp.raw_set("__orb_sse_stream", producer)?;
        resp.raw_set("__orb_sse_keep_alive", keep_alive)?;
        resp.raw_set("status", 200u16)?;
        let hdrs = lua.create_table_with_capacity(0, 3)?;
        hdrs.raw_set("Content-Type", "text/event-stream; charset=utf-8")?;
        hdrs.raw_set("Cache-Control", "no-store")?;
        hdrs.raw_set("X-Accel-Buffering", "no")?;
        resp.raw_set("headers", hdrs)?;
        resp.raw_set("body", "")?;
        return Ok(Value::Table(resp));
    }

    let mut body = String::new();
    match events {
        Value::String(s) => {
            let text = s.to_str()?;
            for line in text.lines() {
                body.push_str("data: ");
                body.push_str(line);
                body.push('\n');
            }
            body.push('\n');
        }
        Value::Table(tbl) => {
            let len = tbl.raw_len();
            if len > 0 {
                for i in 1..=len {
                    if let Ok(item) = tbl.raw_get::<Value>(i) {
                        format_sse_item(&mut body, item)?;
                    }
                }
            } else {
                format_sse_item(&mut body, Value::Table(tbl))?;
            }
        }
        other => {
            let encoded = serde_json::to_string(&other).unwrap_or_default();
            body.push_str("data: ");
            body.push_str(&encoded);
            body.push_str("\n\n");
        }
    }
    let resp = lua.create_table_with_capacity(0, 4)?;
    resp.raw_set("__orb_response", true)?;
    resp.raw_set("status", 200u16)?;
    let hdrs = lua.create_table_with_capacity(0, 3)?;
    hdrs.raw_set("Content-Type", "text/event-stream; charset=utf-8")?;
    hdrs.raw_set("Cache-Control", "no-store")?;
    hdrs.raw_set("X-Accel-Buffering", "no")?;
    resp.raw_set("headers", hdrs)?;
    resp.raw_set("body", body)?;
    Ok(Value::Table(resp))
}

pub(crate) fn format_sse_item(out: &mut String, item: Value) -> LuaResult<()> {
    match item {
        Value::String(s) => {
            for line in s.to_str()?.lines() {
                out.push_str("data: ");
                out.push_str(line);
                out.push('\n');
            }
            out.push('\n');
        }
        Value::Table(t) => {
            if let Ok(id) = t.get::<String>("id") {
                out.push_str("id: ");
                out.push_str(&id);
                out.push('\n');
            }
            if let Ok(ev) = t.get::<String>("event") {
                out.push_str("event: ");
                out.push_str(&ev);
                out.push('\n');
            }
            if let Ok(retry) = t.get::<u64>("retry") {
                out.push_str(&format!("retry: {retry}\n"));
            }
            if let Ok(data) = t.get::<Value>("data") {
                let payload = match data {
                    Value::String(s) => s.to_str()?.to_string(),
                    other => serde_json::to_string(&other).unwrap_or_default(),
                };
                for line in payload.lines() {
                    out.push_str("data: ");
                    out.push_str(line);
                    out.push('\n');
                }
            }
            out.push('\n');
        }
        other => {
            let encoded = serde_json::to_string(&other).unwrap_or_default();
            out.push_str("data: ");
            out.push_str(&encoded);
            out.push_str("\n\n");
        }
    }
    Ok(())
}

/// The `Host` header of the current request, used to tell a same-origin
/// redirect from one that leaves the site.
pub(super) fn request_host_of(ctx: &Table) -> Option<String> {
    let headers = ctx.get::<Table>("headers").ok()?;
    let host = headers.get::<String>("host").ok()?;
    let host = host.trim();
    if host.is_empty() {
        None
    } else {
        Some(host.to_string())
    }
}

/// Validates a redirect target.
///
/// By default only **relative** paths are accepted. `//evil.com` and
/// `/\evil.com` are protocol-relative URLs that browsers resolve to another
/// host — an open redirect that lends the application's own domain to a
/// phishing page. Absolute URLs need an explicit opt-in.
pub(super) fn validate_redirect_target(
    location: &str,
    allow_external: bool,
    request_host: Option<&str>,
) -> LuaResult<String> {
    let loc = location.trim();
    if loc.is_empty() {
        return Err(mlua::Error::RuntimeError(
            "ob:router redirect: the target cannot be empty".into(),
        ));
    }
    // A relative path stays on this site.
    let is_relative = loc.starts_with('/') && !loc.starts_with("//") && !loc.starts_with("/\\");
    if is_relative {
        return Ok(loc.to_string());
    }

    // Everything else leaves the site: a protocol-relative URL (`//host`),
    // a backslash variant (`/\host`) or an absolute URL.
    if !allow_external {
        // An absolute URL pointing at **this** host is not an open redirect —
        // it stays on the site. Accepting it avoids breaking apps that build
        // the target from `APP_URL` or from the request's own host.
        if let Some(host) = request_host {
            let lower = loc.to_ascii_lowercase();
            let site = host.to_ascii_lowercase();
            let matches_origin = |prefix: &str| -> bool {
                lower.strip_prefix(prefix).is_some_and(|rest| {
                    rest.is_empty()
                        || rest.starts_with('/')
                        || rest.starts_with('?')
                        || rest.starts_with('#')
                })
            };
            let same_origin = matches_origin(&format!("http://{site}"))
                || matches_origin(&format!("https://{site}"));
            if same_origin {
                return Ok(loc.to_string());
            }
        }
        return Err(mlua::Error::RuntimeError(format!(
            "ob:router redirect: '{loc}' points to another host; use a relative path or pass {{ allow_external = true }}"
        )));
    }

    // Protocol-relative URLs are external but explicitly allowed.
    if loc.starts_with("//") || loc.starts_with("/\\") {
        return Ok(loc.to_string());
    }

    // Absolute URLs: only http(s) — `javascript:` would be an XSS vector.
    let lower = loc.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Ok(loc.to_string());
    }
    Err(mlua::Error::RuntimeError(format!(
        "ob:router redirect: '{loc}' is not an http(s) URL"
    )))
}

pub(super) fn build_redirect_response_with(
    lua: &Lua,
    location: &str,
    status: u16,
    allow_external: bool,
    request_host: Option<&str>,
) -> LuaResult<Value> {
    let location = validate_redirect_target(location, allow_external, request_host)?;
    let resp = lua.create_table()?;
    resp.set("__orb_response", true)?;
    resp.set("status", status)?;
    let hdrs = lua.create_table()?;
    hdrs.set("Location", location)?;
    resp.set("headers", hdrs)?;
    resp.set("body", "")?;
    Ok(Value::Table(resp))
}

#[allow(dead_code)]
pub(super) fn build_bytes_response(
    lua: &Lua,
    body: &[u8],
    status: u16,
    content_type: &str,
) -> LuaResult<Value> {
    let resp = lua.create_table()?;
    resp.set("__orb_response", true)?;
    resp.set("status", status)?;
    let hdrs = lua.create_table()?;
    hdrs.set("Content-Type", content_type)?;
    resp.set("headers", hdrs)?;
    resp.set("body", lua.create_string(body)?)?;
    Ok(Value::Table(resp))
}

pub(super) fn build_text_response(
    lua: &Lua,
    body: &str,
    status: u16,
    content_type: &str,
) -> LuaResult<Value> {
    let resp = lua.create_table()?;
    resp.set("__orb_response", true)?;
    resp.set("status", status)?;
    let hdrs = lua.create_table()?;
    hdrs.set("Content-Type", content_type)?;
    resp.set("headers", hdrs)?;
    resp.set("body", body)?;
    Ok(Value::Table(resp))
}

pub(super) fn build_not_found_marker(lua: &Lua, body: Option<String>) -> LuaResult<Value> {
    let resp = lua.create_table()?;
    resp.set("__orb_not_found", true)?;
    if let Some(b) = body {
        resp.set("body", b)?;
    }
    Ok(Value::Table(resp))
}

pub(super) fn is_vnode(val: &Value) -> bool {
    matches!(val, Value::Table(t) if t.get::<bool>("__orb_vnode").unwrap_or(false))
}

pub(super) fn is_special_response(val: &Value) -> bool {
    matches!(
        val,
        Value::Table(t)
            if t.get::<bool>("__orb_response").unwrap_or(false)
                || t.get::<bool>("__orb_not_found").unwrap_or(false)
                || t.contains_key("status").unwrap_or(false)
    )
}

pub(super) fn ensure_response_headers(lua: &Lua, resp_tbl: &Table) -> LuaResult<Table> {
    match resp_tbl.get::<Table>("headers") {
        Ok(h) => Ok(h),
        Err(_) => {
            let h = lua.create_table()?;
            resp_tbl.set("headers", h.clone())?;
            Ok(h)
        }
    }
}
