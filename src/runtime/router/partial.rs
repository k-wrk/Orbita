//! Partial responses: render one block of a page on its own.
//!
//! A block is any element carrying `data-live="name"`. A request for `?partial=name` (or a handler
//! calling `ctx:render_partial("name")`, the same mechanism) gets just that element, with no layout
//! around it, so a page can swap one region without a reload.

use super::*;

const VOID: [&str; 14] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

/// The name a request asked for: `ctx:render_partial` wins over `?partial=`.
pub(super) fn requested(ctx: &Table) -> Option<String> {
    if let Ok(name) = ctx.raw_get::<String>("__partial")
        && !name.is_empty()
    {
        return Some(name);
    }
    let q = ctx.raw_get::<Table>("query").ok()?;
    let name = q.get::<String>("partial").ok()?;
    (!name.is_empty()).then_some(name)
}

/// The outer HTML of the first element with `data-live="name"`, or `None`.
pub(crate) fn extract_block(html: &str, name: &str) -> Option<String> {
    let b = html.as_bytes();
    let mut i = 0;
    let mut depth_from: Option<(usize, String, usize)> = None; // (start, tag, depth)
    while i < b.len() {
        if b[i] != b'<' {
            i += 1;
            continue;
        }
        if html[i..].starts_with("<!--") {
            i = html[i..].find("-->").map_or(b.len(), |e| i + e + 3);
            continue;
        }
        let closing = b.get(i + 1) == Some(&b'/');
        let name_start = i + if closing { 2 } else { 1 };
        let Some(end) = tag_end(html, i) else { break };
        let tag: String = html[name_start..end]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
            .collect::<String>()
            .to_ascii_lowercase();
        if tag.is_empty() {
            i = end + 1;
            continue;
        }
        let inner = &html[name_start + tag.len()..end];
        let self_closing = inner.trim_end().ends_with('/') || VOID.contains(&tag.as_str());
        if !closing && (tag == "script" || tag == "style") && !self_closing {
            let close = format!("</{tag}");
            let from = end + 1;
            let stop = html[from..]
                .to_ascii_lowercase()
                .find(&close)
                .map_or(b.len(), |p| from + p);
            let after = html[stop..].find('>').map_or(b.len(), |p| stop + p + 1);
            if let Some((start, ref t, depth)) = depth_from
                && depth == 0
                && *t == tag
            {
                return Some(html[start..after].to_string());
            }
            i = after;
            continue;
        }
        match &mut depth_from {
            None => {
                if !closing && has_marker(inner, name) {
                    if self_closing {
                        return Some(html[i..=end].to_string());
                    }
                    depth_from = Some((i, tag, 1));
                }
            }
            Some((start, open_tag, depth)) => {
                if tag == *open_tag && !self_closing {
                    if closing {
                        *depth -= 1;
                        if *depth == 0 {
                            return Some(html[*start..=end].to_string());
                        }
                    } else {
                        *depth += 1;
                    }
                }
            }
        }
        i = end + 1;
    }
    None
}

/// Index of the `>` that ends the tag starting at `from`, skipping quoted attribute values.
fn tag_end(html: &str, from: usize) -> Option<usize> {
    let mut quote: Option<u8> = None;
    for (off, &c) in html.as_bytes()[from..].iter().enumerate() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, b'"') | (None, b'\'') => quote = Some(c),
            (None, b'>') => return Some(from + off),
            _ => {}
        }
    }
    None
}

fn has_marker(attrs: &str, name: &str) -> bool {
    ["\"", "'"].iter().any(|q| {
        let needle = format!("data-live={q}{name}{q}");
        attrs
            .match_indices(&needle)
            .any(|(p, _)| p == 0 || attrs.as_bytes()[p - 1].is_ascii_whitespace())
    })
}

/// The browser helper behind `data-live-form`, embedded so it updates with the binary.
pub(super) const LIVE_JS_PATH: &str = "/_orbita/live.js";
const LIVE_JS: &str = include_str!("../../../templates/assets/live.js");

impl OrbRouter {
    /// `/_orbita/live.js`, or `None` for any other path.
    pub(super) fn builtin_live_script(&self, lua: &Lua, path: &str) -> LuaResult<Option<Value>> {
        if path != LIVE_JS_PATH {
            return Ok(None);
        }
        let resp = build_text_response(lua, LIVE_JS, 200, "text/javascript; charset=utf-8")?;
        if let Value::Table(ref t) = resp
            && let Ok(h) = t.get::<Table>("headers")
        {
            h.set("Cache-Control", "no-cache")?;
            h.set("X-Content-Type-Options", "nosniff")?;
        }
        Ok(Some(resp))
    }

    /// When the request asked for a partial, the block alone as a response (a 404 when the page has
    /// no such block); `None` when it did not.
    pub(super) fn partial_response(
        &self,
        lua: &Lua,
        ctx: &Table,
        html: &str,
    ) -> LuaResult<Option<Value>> {
        let Some(name) = requested(ctx) else {
            return Ok(None);
        };
        let resp = match extract_block(html, &name) {
            Some(block) => {
                build_html_response(lua, Value::String(lua.create_string(&block)?), 200)?
            }
            None => build_text_response(
                lua,
                &format!("No block data-live=\"{name}\" on this page"),
                404,
                "text/plain; charset=utf-8",
            )?,
        };
        if let Value::Table(ref t) = resp
            && let Ok(h) = t.get::<Table>("headers")
        {
            h.set("Vary", "X-Requested-With")?;
            h.set("Cache-Control", "no-store")?;
            h.set("X-Content-Type-Options", "nosniff")?;
        }
        Ok(Some(resp))
    }
}

#[cfg(test)]
mod tests {
    use super::extract_block;

    #[test]
    fn extracts_a_nested_block_with_the_same_tag() {
        let html =
            r#"<main><div data-live="feed"><div>a</div><div>b</div></div><div>other</div></main>"#;
        assert_eq!(
            extract_block(html, "feed").unwrap(),
            r#"<div data-live="feed"><div>a</div><div>b</div></div>"#
        );
    }

    #[test]
    fn ignores_comments_scripts_and_quoted_angle_brackets() {
        let html = r#"<!-- <div data-live="x"> --><script>"<div data-live='x'>"</script><section data-live="x" title="a>b"><p>ok</p></section>"#;
        assert_eq!(
            extract_block(html, "x").unwrap(),
            r#"<section data-live="x" title="a>b"><p>ok</p></section>"#
        );
    }

    #[test]
    fn missing_block_and_prefix_names_do_not_match() {
        let html = r#"<div data-live="feed-2">x</div>"#;
        assert!(extract_block(html, "feed").is_none());
        assert!(extract_block(html, "nope").is_none());
    }

    #[test]
    fn void_elements_inside_do_not_unbalance() {
        let html = r#"<ul data-live="l"><li><img src="a"><br></li></ul><p>x</p>"#;
        assert_eq!(
            extract_block(html, "l").unwrap(),
            r#"<ul data-live="l"><li><img src="a"><br></li></ul>"#
        );
    }
}
