use super::*;

pub(super) fn build_cached_static_response(
    lua: &Lua,
    body: &[u8],
    content_type: &str,
    etag: &str,
    cache_control: &str,
    if_none_match: Option<&str>,
    is_head: bool,
) -> LuaResult<Value> {
    if let Some(inm) = if_none_match
        && crate::runtime::cache::etag_matches(inm, etag)
    {
        let resp = lua.create_table()?;
        resp.set("__orb_response", true)?;
        resp.set("status", 304u16)?;
        let hdrs = lua.create_table()?;
        hdrs.set("ETag", etag)?;
        hdrs.set("Cache-Control", cache_control)?;
        resp.set("headers", hdrs)?;
        resp.set("body", "")?;
        return Ok(Value::Table(resp));
    }

    let resp = lua.create_table()?;
    resp.set("__orb_response", true)?;
    resp.set("status", 200u16)?;
    let hdrs = lua.create_table()?;
    hdrs.set("Content-Type", content_type)?;
    hdrs.set("ETag", etag)?;
    hdrs.set("Cache-Control", cache_control)?;
    resp.set("headers", hdrs)?;
    if is_head {
        resp.set("body", "")?;
    } else {
        resp.set("body", lua.create_string(body)?)?;
    }
    Ok(Value::Table(resp))
}

pub(super) fn guess_mime(path: &str) -> &'static str {
    match Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("css") => "text/css; charset=utf-8",
        Some("js" | "mjs") => "application/javascript; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("pdf") => "application/pdf",
        Some("wasm") => "application/wasm",
        Some("xml") => "application/xml; charset=utf-8",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

impl OrbRouter {
    pub(super) fn try_serve_static(
        &self,
        lua: &Lua,
        req: &Table,
        method: &str,
        raw_path: &str,
        decoded_path: &str,
    ) -> LuaResult<Option<Value>> {
        let (mounts, ctx) = {
            let st = self
                .state
                .read()
                .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;
            if st.statics.is_empty() {
                return Ok(None);
            }
            let list: Vec<(String, String)> = st
                .statics
                .iter()
                .map(|m| (m.prefix.clone(), m.dir.clone()))
                .collect();
            (list, st.ctx.clone())
        };

        let if_none_match = extract_request_header(req, "if-none-match");
        let is_watch = crate::watch::watch_boot_id() > 0;
        let has_query_v = req
            .get::<Table>("query")
            .ok()
            .and_then(|q| q.get::<String>("v").ok())
            .map(|v| !v.is_empty())
            .unwrap_or(false);
        let is_versioned = has_query_v
            || raw_path
                .split_once('?')
                .map(|(_, q)| q.split('&').any(|p| p.starts_with("v=")))
                .unwrap_or(false);
        let cache_control = static_cache_control(is_watch || !self.is_prod(), is_versioned);

        for (prefix, dir) in mounts {
            let norm_prefix = format!("/{}", prefix.trim_matches('/'));
            let rel = if norm_prefix == "/" {
                decoded_path.trim_start_matches('/')
            } else if let Some(rest) = decoded_path.strip_prefix(&format!("{norm_prefix}/")) {
                rest
            } else {
                continue;
            };

            let rel = rel.trim_start_matches('/');
            if rel.is_empty() || rel.contains("..") || rel.contains('\\') {
                continue;
            }

            let norm_dir = dir
                .trim_start_matches("./")
                .trim_end_matches('/')
                .replace('\\', "/");
            let asset_rel = if norm_dir.is_empty() || norm_dir == "." {
                rel.to_string()
            } else {
                format!("{norm_dir}/{rel}")
            };

            // 1. Embedded bundle first (binary-safe)
            if let Some(ref embedded) = ctx.embedded_files {
                let key = format!("__embed__/{asset_rel}");
                if let Some(bytes) = embedded.get(&key).or_else(|| embedded.get(&asset_rel)) {
                    let cache_key = format!("embed:{asset_rel}");
                    let (etag, _) =
                        crate::runtime::cache::cached_asset_etag(&cache_key, None, bytes);
                    let mime = guess_mime(rel);
                    return Ok(Some(build_cached_static_response(
                        lua,
                        bytes,
                        mime,
                        &etag,
                        cache_control,
                        if_none_match.as_deref(),
                        method == "HEAD",
                    )?));
                }
            }

            // 2. Filesystem fallback (binary-safe)
            let mount_root = if norm_dir.is_empty() || norm_dir == "." {
                ctx.project_dir.clone()
            } else {
                ctx.project_dir.join(&norm_dir)
            };
            let full_path = mount_root.join(rel);
            // L-09/static: a symlink inside the mounted static dir must not escape
            // the mounted root (e.g. pointing to ../.env or ../storage/.app_secret).
            let inside_root = match (full_path.canonicalize(), mount_root.canonicalize()) {
                (Ok(f), Ok(r)) => f.starts_with(r),
                _ => false,
            };
            if inside_root
                && full_path.is_file()
                && let Ok(bytes) = std::fs::read(&full_path)
            {
                let mtime = std::fs::metadata(&full_path)
                    .ok()
                    .and_then(|m| m.modified().ok());
                let cache_key = format!("fs:{}", full_path.to_string_lossy());
                let (etag, _) = crate::runtime::cache::cached_asset_etag(&cache_key, mtime, &bytes);
                let mime = guess_mime(rel);
                return Ok(Some(build_cached_static_response(
                    lua,
                    &bytes,
                    mime,
                    &etag,
                    cache_control,
                    if_none_match.as_deref(),
                    method == "HEAD",
                )?));
            }
        }

        Ok(None)
    }
}

/// `Cache-Control` for a static file. Outside production every file is revalidated (`no-cache`) so
/// an edit shows up at once; in production a hashed URL (`?v=`) is immutable for a year and any
/// other is cached for an hour.
pub(super) fn static_cache_control(development: bool, versioned: bool) -> &'static str {
    if development {
        "no-cache"
    } else if versioned {
        "public, max-age=31536000, immutable"
    } else {
        "public, max-age=3600"
    }
}

#[cfg(test)]
mod tests {
    use super::static_cache_control;

    #[test]
    fn caching_follows_the_environment_and_the_hash() {
        assert_eq!(static_cache_control(true, true), "no-cache");
        assert_eq!(static_cache_control(true, false), "no-cache");
        assert_eq!(
            static_cache_control(false, true),
            "public, max-age=31536000, immutable"
        );
        assert_eq!(static_cache_control(false, false), "public, max-age=3600");
    }
}
