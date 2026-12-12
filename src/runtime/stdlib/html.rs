use super::*;

// ============================================================================
// orb:html (SSR for .luax / JSX in Lua)
// ============================================================================

pub fn build_html_module(lua: &Lua, ctx: RuntimeContext) -> LuaResult<Table> {
    let t = lua.create_table()?;

    t.set("jsx", create_jsx_fn(lua)?)?;
    t.set(
        "render",
        lua.create_function(|_, node: Value| render_vnode(&node))?,
    )?;
    t.set(
        "escape",
        lua.create_function(|_, text: String| Ok(escape_html(&text)))?,
    )?;
    // Escaping for a JavaScript string literal.
    //
    // `escape_html` is not enough inside `<script>`: `</script>` still closes
    // the element, and a quote still ends the literal.
    t.set(
        "escape_js",
        lua.create_function(|_, text: String| Ok(escape_js(&text)))?,
    )?;
    // Escaping for a URL attribute, rejecting dangerous schemes.
    t.set(
        "escape_url",
        lua.create_function(|_, url: String| Ok(escape_url(&url)))?,
    )?;
    t.set(
        "raw",
        lua.create_function(|lua, raw_html: String| {
            let node = lua.create_table()?;
            node.set("__orb_vnode", true)?;
            node.set("__orb_raw", true)?;
            node.set("html", raw_html)?;
            Ok(Value::Table(node))
        })?,
    )?;
    let ctx_inline = ctx.clone();
    t.set(
        "render_template",
        lua.create_function(move |lua, (raw_tpl, data): (String, Option<Table>)| {
            let compiled = crate::runtime::cache::get_or_compile_inline_template(
                &raw_tpl,
                "@inline_template",
            )?;
            render_compiled_template(lua, &compiled, data, "@inline_template", Some(&ctx_inline))
        })?,
    )?;

    let ctx_tpl = ctx.clone();
    t.set(
        "template",
        lua.create_function(move |lua, (rel_path, data): (String, Option<Table>)| {
            let (compiled, chunk_name) =
                crate::runtime::cache::get_or_compile_template_file(&ctx_tpl, &rel_path)?;
            render_compiled_template(lua, &compiled, data, &chunk_name, Some(&ctx_tpl))
        })?,
    )?;

    let ctx_asset = ctx.clone();
    t.set(
        "asset",
        lua.create_function(move |_, path: String| {
            Ok(crate::runtime::cache::resolve_asset_url(&ctx_asset, &path))
        })?,
    )?;
    t.set(
        "island",
        lua.create_function(
            |lua, (name, props, fallback): (String, Option<Value>, Option<Value>)| {
                let props_tbl = lua.create_table()?;
                props_tbl.set("data-orb-island", name)?;
                if let Some(p) = props {
                    let json_val: serde_json::Value = lua.from_value(p)?;
                    let encoded = serde_json::to_string(&json_val).map_err(|e| {
                        mlua::Error::RuntimeError(format!("html.island props: {e}"))
                    })?;
                    props_tbl.set("data-orb-props", encoded)?;
                }
                let children = lua.create_table()?;
                if let Some(fb) = fallback {
                    children.set(1, fb)?;
                }
                let node = lua.create_table()?;
                node.set("__orb_vnode", true)?;
                node.set("tag", "div")?;
                node.set("props", props_tbl)?;
                node.set("children", children)?;
                Ok(Value::Table(node))
            },
        )?,
    )?;

    Ok(t)
}

pub fn create_jsx_fn(lua: &Lua) -> LuaResult<Function> {
    lua.create_function(
        |lua, (tag, props, children): (Value, Option<Table>, Option<Table>)| {
            let props_tbl = match props {
                Some(p) => p,
                None => lua.create_table()?,
            };
            let children_tbl = match children {
                Some(c) => c,
                None => lua.create_table()?,
            };

            // If the tag is a component (a Lua function), call the component with props + children
            if let Value::Function(func) = tag {
                props_tbl.set("children", children_tbl)?;
                return func.call::<Value>(props_tbl);
            }

            let node = lua.create_table()?;
            node.set("__orb_vnode", true)?;
            node.set("tag", tag)?;
            node.set("props", props_tbl)?;
            node.set("children", children_tbl)?;
            Ok(Value::Table(node))
        },
    )
}

pub fn render_vnode(val: &Value) -> LuaResult<String> {
    match val {
        Value::Nil | Value::Boolean(false) => Ok(String::new()),
        Value::Boolean(true) => Ok(String::new()),
        Value::Integer(n) => Ok(n.to_string()),
        Value::Number(f) => Ok(f.to_string()),
        Value::String(s) => Ok(escape_html(&s.to_str()?)),
        Value::Table(tbl) => {
            if !tbl.get::<bool>("__orb_vnode").unwrap_or(false) {
                // Array of children
                let mut out = String::new();
                let len = tbl.raw_len();
                for i in 1..=len {
                    let item: Value = tbl.raw_get(i)?;
                    out.push_str(&render_vnode(&item)?);
                }
                return Ok(out);
            }

            if tbl.get::<bool>("__orb_raw").unwrap_or(false) {
                return Ok(tbl.get::<String>("html").unwrap_or_default());
            }

            let tag = tbl.get::<String>("tag").unwrap_or_default();
            let children_val = tbl.get::<Value>("children").unwrap_or(Value::Nil);

            // Fragmento (<>...</>)
            if tag.is_empty() {
                return render_vnode(&children_val);
            }

            let mut out = String::new();
            out.push('<');
            out.push_str(&tag);

            if let Ok(props) = tbl.get::<Table>("props") {
                let mut pairs: Vec<(String, Value)> = Vec::new();
                for pair in props.pairs::<String, Value>() {
                    let (k, v) = pair?;
                    if k != "children" {
                        pairs.push((k, v));
                    }
                }
                pairs.sort_by(|a, b| a.0.cmp(&b.0));

                for (k, v) in pairs {
                    match v {
                        Value::Boolean(true) => {
                            out.push(' ');
                            out.push_str(&k);
                        }
                        Value::Boolean(false) | Value::Nil => {}
                        Value::String(s) => {
                            out.push(' ');
                            out.push_str(&k);
                            out.push_str("=\"");
                            out.push_str(&escape_html(&s.to_str()?));
                            out.push('"');
                        }
                        Value::Integer(n) => {
                            out.push_str(&format!(" {k}=\"{n}\""));
                        }
                        Value::Number(f) => {
                            out.push_str(&format!(" {k}=\"{f}\""));
                        }
                        _ => {}
                    }
                }
            }

            if is_void_tag(&tag) {
                out.push_str(" />");
                return Ok(out);
            }

            out.push('>');
            out.push_str(&render_vnode(&children_val)?);
            out.push_str("</");
            out.push_str(&tag);
            out.push('>');
            Ok(out)
        }
        other => Ok(escape_html(&format!("{other:?}"))),
    }
}

pub(super) fn is_void_tag(tag: &str) -> bool {
    matches!(
        tag.to_ascii_lowercase().as_str(),
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

/// Escapes a string for use inside a JavaScript string literal.
///
/// `escape_html` is not enough in a `<script>` block: `</script>` closes the
/// element whatever the escaping, and a quote still terminates the literal.
pub fn escape_js(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\'' => out.push_str("\\'"),
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            c => out.push(c),
        }
    }
    out
}

/// Escapes a URL for use in an `href`/`src` attribute.
///
/// A URL whose scheme is not `http`, `https`, `mailto` or a relative path is
/// rejected: `javascript:` and `data:` are the usual XSS vectors.
pub fn escape_url(input: &str) -> String {
    let trimmed = input.trim();
    let lowered = trimmed.to_ascii_lowercase();
    let scheme_ok = lowered.starts_with("http://")
        || lowered.starts_with("https://")
        || lowered.starts_with("mailto:")
        || lowered.starts_with('/')
        || lowered.starts_with('#')
        || lowered.starts_with('?')
        || !lowered.contains(':');
    if !scheme_ok {
        return String::new();
    }
    let mut out = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        match ch {
            '"' => out.push_str("%22"),
            '\'' => out.push_str("%27"),
            '<' => out.push_str("%3C"),
            '>' => out.push_str("%3E"),
            '`' => out.push_str("%60"),
            ' ' => out.push_str("%20"),
            c => out.push(c),
        }
    }
    out
}

pub fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

#[allow(dead_code)]
pub fn render_html_template(
    lua: &Lua,
    template_src: &str,
    data: Option<Table>,
    chunk_name: &str,
) -> LuaResult<String> {
    let compiled = crate::runtime::cache::get_or_compile_inline_template(template_src, chunk_name)?;
    render_compiled_template(lua, &compiled, data, chunk_name, None)
}
