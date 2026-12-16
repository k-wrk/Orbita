use super::*;

// ============================================================================
// Layer 2: HTTP Asset ETag Cache & `{{ asset('...') }}` Helper
// ============================================================================

pub(super) struct CachedAssetMeta {
    pub(super) hash8: String,
    pub(super) etag: String,
    pub(super) mtime: Option<SystemTime>,
}

pub(super) static ASSET_META_CACHE: OnceLock<Mutex<HashMap<String, CachedAssetMeta>>> =
    OnceLock::new();

pub(super) static STATIC_MOUNTS: OnceLock<Mutex<Vec<(String, String)>>> = OnceLock::new();

pub(super) fn asset_meta_cache() -> &'static Mutex<HashMap<String, CachedAssetMeta>> {
    ASSET_META_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(super) fn static_mounts() -> &'static Mutex<Vec<(String, String)>> {
    STATIC_MOUNTS.get_or_init(|| Mutex::new(Vec::new()))
}

pub fn asset_cache_len() -> usize {
    asset_meta_cache().lock().map(|m| m.len()).unwrap_or(0)
}

pub fn register_static_mount(prefix: &str, dir: &str) {
    let norm_prefix = format!("/{}", prefix.trim_matches('/'));
    let norm_dir = dir
        .trim_start_matches("./")
        .trim_end_matches('/')
        .replace('\\', "/");
    if let Ok(mut mounts) = static_mounts().lock()
        && !mounts
            .iter()
            .any(|(p, d)| p == &norm_prefix && d == &norm_dir)
    {
        mounts.push((norm_prefix, norm_dir));
    }
}

pub fn short_sha256(bytes: &[u8], hex_len: usize) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let full = hex::encode(hasher.finalize());
    full.chars().take(hex_len).collect()
}

/// Computes or retrieves a cached `(etag, hash8)` pair for an asset's bytes.
pub fn cached_asset_etag(
    cache_key: &str,
    mtime: Option<SystemTime>,
    bytes: &[u8],
) -> (String, String) {
    if let Ok(guard) = asset_meta_cache().lock()
        && let Some(meta) = guard.get(cache_key)
        && meta.mtime == mtime
    {
        return (meta.etag.clone(), meta.hash8.clone());
    }

    let hash16 = short_sha256(bytes, 16);
    let hash8 = hash16[..8].to_string();
    let etag = format!("\"{hash16}\"");

    if let Ok(mut guard) = asset_meta_cache().lock() {
        guard.insert(
            cache_key.to_string(),
            CachedAssetMeta {
                hash8: hash8.clone(),
                etag: etag.clone(),
                mtime,
            },
        );
    }

    (etag, hash8)
}

/// Checks whether a request `If-None-Match` header matches the computed `etag`.
pub fn etag_matches(if_none_match: &str, etag: &str) -> bool {
    let target = etag.trim().trim_start_matches("W/").trim();
    for candidate in if_none_match.split(',') {
        let c = candidate.trim();
        if c == "*" {
            return true;
        }
        let cleaned = c.trim_start_matches("W/").trim();
        if cleaned == target {
            return true;
        }
    }
    false
}

/// Resolves a logical asset path (e.g. `"styles.css"` or `"/public/styles.css"`)
/// into a versioned URL like `"/public/styles.css?v=9f3a1c2d"`.
pub fn resolve_asset_url(ctx: &RuntimeContext, input: &str) -> String {
    let trimmed = input.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.starts_with("//")
        || trimmed.starts_with("data:")
    {
        return trimmed.to_string();
    }

    let mut mounts = static_mounts()
        .lock()
        .map(|m| m.clone())
        .unwrap_or_default();
    if mounts.is_empty() {
        mounts.push(("/public".to_string(), "public".to_string()));
    }

    // Build candidate (prefix, dir, rel) tuples
    let mut candidates: Vec<(String, String, String)> = Vec::new();
    for (prefix, dir) in mounts.iter().rev() {
        if let Some(rest) = trimmed.strip_prefix(&format!("{prefix}/")) {
            let rel = rest.trim_start_matches('/').to_string();
            candidates.push((prefix.clone(), dir.clone(), rel));
        } else if let Some(rest) = trimmed.strip_prefix(&format!("{dir}/")) {
            let rel = rest.trim_start_matches('/').to_string();
            candidates.push((prefix.clone(), dir.clone(), rel));
        }
    }
    if candidates.is_empty() {
        let rel = trimmed.trim_start_matches('/').to_string();
        for (prefix, dir) in mounts.iter().rev() {
            candidates.push((prefix.clone(), dir.clone(), rel.clone()));
        }
    }

    for (prefix, dir, rel) in &candidates {
        if rel.contains("..") {
            continue;
        }
        let base_url = if prefix == "/" {
            format!("/{rel}")
        } else {
            format!("{prefix}/{rel}")
        };
        let asset_rel = format!("{dir}/{rel}");

        // 1. Embedded bundle
        if let Some(ref embedded) = ctx.embedded_files {
            let embed_key = format!("__embed__/{asset_rel}");
            if let Some(bytes) = embedded
                .get(&embed_key)
                .or_else(|| embedded.get(&asset_rel))
            {
                let cache_key = format!("embed:{asset_rel}");
                let (_, hash8) = cached_asset_etag(&cache_key, None, bytes);
                return format!("{base_url}?v={hash8}");
            }
            continue;
        }

        // 2. Filesystem
        let full_path = ctx.project_dir.join(&asset_rel);
        if !full_path.is_file() {
            continue;
        }

        let cache_key = format!("fs:{}", full_path.to_string_lossy());
        let mtime = std::fs::metadata(&full_path)
            .ok()
            .and_then(|m| m.modified().ok());

        if let Ok(guard) = asset_meta_cache().lock()
            && let Some(meta) = guard.get(&cache_key)
            && meta.mtime == mtime
        {
            return format!("{base_url}?v={}", meta.hash8);
        }

        if let Ok(bytes) = std::fs::read(&full_path) {
            let (_, hash8) = cached_asset_etag(&cache_key, mtime, &bytes);
            return format!("{base_url}?v={hash8}");
        }
    }

    // Fallback when asset does not exist: a link with no hash, and a warning (once per name).
    warn_missing_asset(trimmed);
    if let Some((prefix, _, rel)) = candidates.first() {
        if prefix == "/" {
            format!("/{rel}")
        } else {
            format!("{prefix}/{rel}")
        }
    } else {
        trimmed.to_string()
    }
}

/// Says once per name that `asset("name")` found no file, so a broken link is noticed at the first
/// render rather than as a 404 in a browser.
fn warn_missing_asset(name: &str) {
    static SEEN: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();
    let seen = SEEN.get_or_init(|| Mutex::new(std::collections::HashSet::new()));
    if let Ok(mut set) = seen.lock()
        && set.insert(name.to_string())
    {
        eprintln!(
            "[warn] asset(\"{name}\"): no such file in the static folders, the link is left without a hash"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permissions::Permissions;

    #[test]
    fn the_asset_url_changes_when_the_file_changes_and_a_missing_file_keeps_a_plain_link() {
        let dir = std::env::temp_dir().join(format!("orb-asset-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("assets_t1")).unwrap();
        let file = dir.join("assets_t1/app.css");
        std::fs::write(&file, "a{color:red}").unwrap();
        register_static_mount("/assets_t1", "assets_t1");
        let ctx = RuntimeContext {
            project_dir: dir.clone(),
            permissions: Arc::new(Permissions::default()),
            embedded_files: None,
            script_args: Arc::new(Vec::new()),
        };

        let first = resolve_asset_url(&ctx, "app.css");
        assert!(first.starts_with("/assets_t1/app.css?v="), "{first}");
        assert_eq!(
            resolve_asset_url(&ctx, "app.css"),
            first,
            "stable while unchanged"
        );

        std::fs::write(&file, "a{color:blue}").unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(later)
            .unwrap();
        let second = resolve_asset_url(&ctx, "app.css");
        assert_ne!(second, first, "a changed file gets a new hash");

        assert_eq!(
            resolve_asset_url(&ctx, "https://cdn.test/x.js"),
            "https://cdn.test/x.js"
        );
        assert!(!resolve_asset_url(&ctx, "missing_t1.css").contains("?v="));
        let _ = std::fs::remove_dir_all(dir);
    }
}
