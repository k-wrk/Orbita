use super::*;

// ============================================================================
// Layer 1: Compiled `.html` Template Cache
// ============================================================================

pub(super) struct CachedTemplate {
    pub(super) compiled: String,
    pub(super) mtime: Option<SystemTime>,
}

pub(super) static TEMPLATE_CACHE: OnceLock<RwLock<HashMap<String, CachedTemplate>>> =
    OnceLock::new();

pub(super) fn template_cache() -> &'static RwLock<HashMap<String, CachedTemplate>> {
    TEMPLATE_CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

pub fn template_cache_len() -> usize {
    template_cache().read().map(|m| m.len()).unwrap_or(0)
}

#[allow(dead_code)]
pub fn clear_template_cache() {
    if let Ok(mut m) = template_cache().write() {
        m.clear();
    }
}

/// Compiles a template file from the embedded bundle or filesystem, caching
/// the resulting Luau source in memory.
///
/// - In production / embedded binaries: compiles once per path and skips
///   subsequent disk reads and HTML parsing.
/// - In `--watch` dev mode: checks file `mtime` and recompiles automatically
///   whenever the `.html` file changes.
pub fn get_or_compile_template_file(
    ctx: &RuntimeContext,
    rel_path: &str,
) -> LuaResult<(String, String)> {
    let norm = rel_path.trim_start_matches("./").replace('\\', "/");
    let chunk_name = format!("@{norm}");
    let is_watch = crate::watch::watch_boot_id() > 0;

    // 1. Embedded bundle (immutable for process lifetime)
    if let Some(ref embedded) = ctx.embedded_files {
        let cache_key = format!("embed:{norm}");
        if let Ok(guard) = template_cache().read()
            && let Some(entry) = guard.get(&cache_key)
        {
            return Ok((entry.compiled.clone(), chunk_name));
        }

        let candidates = [
            norm.clone(),
            format!("src/{norm}"),
            format!("__embed__/{norm}"),
        ];
        let mut found = None;
        for c in &candidates {
            if let Some(bytes) = embedded.get(c) {
                found = Some(String::from_utf8_lossy(bytes).to_string());
                break;
            }
        }
        let tpl_src = found.ok_or_else(|| {
            mlua::Error::RuntimeError(format!("template '{rel_path}' not found in bundle"))
        })?;
        let compiled = crate::template::compile_template(&tpl_src)
            .map_err(|e| mlua::Error::RuntimeError(format!("template '{chunk_name}': {e}")))?;

        if let Ok(mut guard) = template_cache().write() {
            guard.insert(
                cache_key,
                CachedTemplate {
                    compiled: compiled.clone(),
                    mtime: None,
                },
            );
        }
        return Ok((compiled, chunk_name));
    }

    // 2. Filesystem — in production mode (!is_watch), check cache BEFORE any disk stat() syscall!
    let prod_key = format!("fs:{}:{norm}", ctx.project_dir.to_string_lossy());
    if !is_watch
        && let Ok(guard) = template_cache().read()
        && let Some(entry) = guard.get(&prod_key)
    {
        return Ok((entry.compiled.clone(), chunk_name));
    }

    let p1 = ctx.project_dir.join(&norm);
    let p2 = ctx.project_dir.join("src").join(&norm);
    let target = if p1.is_file() { p1 } else { p2 };
    let cache_key = if is_watch {
        format!("fs:{}", target.to_string_lossy())
    } else {
        prod_key
    };

    let current_mtime = if is_watch {
        std::fs::metadata(&target)
            .ok()
            .and_then(|m| m.modified().ok())
    } else {
        None
    };

    if is_watch
        && let Ok(guard) = template_cache().read()
        && let Some(entry) = guard.get(&cache_key)
        && current_mtime.is_some()
        && entry.mtime == current_mtime
    {
        return Ok((entry.compiled.clone(), chunk_name));
    }

    let tpl_src = std::fs::read_to_string(&target)
        .map_err(|e| mlua::Error::RuntimeError(format!("template '{rel_path}': {e}")))?;
    let compiled = crate::template::compile_template(&tpl_src)
        .map_err(|e| mlua::Error::RuntimeError(format!("template '{chunk_name}': {e}")))?;

    if let Ok(mut guard) = template_cache().write() {
        guard.insert(
            cache_key,
            CachedTemplate {
                compiled: compiled.clone(),
                mtime: current_mtime,
            },
        );
    }

    Ok((compiled, chunk_name))
}

/// Compiles an inline template string with bounded in-memory caching keyed by SHA-256.
pub fn get_or_compile_inline_template(template_src: &str, chunk_name: &str) -> LuaResult<String> {
    let hash = short_sha256(template_src.as_bytes(), 16);
    let cache_key = format!("inline:{hash}");

    if let Ok(guard) = template_cache().read()
        && let Some(entry) = guard.get(&cache_key)
    {
        return Ok(entry.compiled.clone());
    }

    let compiled = crate::template::compile_template(template_src)
        .map_err(|e| mlua::Error::RuntimeError(format!("template '{chunk_name}': {e}")))?;

    if let Ok(mut guard) = template_cache().write() {
        // Prevent unbounded growth for dynamically generated inline templates
        if guard.len() < 512 {
            guard.insert(
                cache_key,
                CachedTemplate {
                    compiled: compiled.clone(),
                    mtime: None,
                },
            );
        }
    }

    Ok(compiled)
}

#[allow(dead_code)]
pub fn read_file_mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok().and_then(|m| m.modified().ok())
}
