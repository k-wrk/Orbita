use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant, SystemTime};

use mlua::{Function, Lua, LuaSerdeExt, Result as LuaResult, Table, Value};
use sha2::{Digest, Sha256};

use crate::runtime::stdlib::RuntimeContext;

// ============================================================================
// Layer 1: Compiled `.html` Template Cache
// ============================================================================

struct CachedTemplate {
    compiled: String,
    mtime: Option<SystemTime>,
}

static TEMPLATE_CACHE: OnceLock<RwLock<HashMap<String, CachedTemplate>>> = OnceLock::new();

fn template_cache() -> &'static RwLock<HashMap<String, CachedTemplate>> {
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
        if let Ok(guard) = template_cache().read() {
            if let Some(entry) = guard.get(&cache_key) {
                return Ok((entry.compiled.clone(), chunk_name));
            }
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
    if !is_watch {
        if let Ok(guard) = template_cache().read() {
            if let Some(entry) = guard.get(&prod_key) {
                return Ok((entry.compiled.clone(), chunk_name));
            }
        }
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

    if is_watch {
        if let Ok(guard) = template_cache().read() {
            if let Some(entry) = guard.get(&cache_key) {
                if current_mtime.is_some() && entry.mtime == current_mtime {
                    return Ok((entry.compiled.clone(), chunk_name));
                }
            }
        }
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

    if let Ok(guard) = template_cache().read() {
        if let Some(entry) = guard.get(&cache_key) {
            return Ok(entry.compiled.clone());
        }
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

// ============================================================================
// Layer 2: HTTP Asset ETag Cache & `{{ asset('...') }}` Helper
// ============================================================================

struct CachedAssetMeta {
    hash8: String,
    etag: String,
    mtime: Option<SystemTime>,
}

static ASSET_META_CACHE: OnceLock<Mutex<HashMap<String, CachedAssetMeta>>> = OnceLock::new();
static STATIC_MOUNTS: OnceLock<Mutex<Vec<(String, String)>>> = OnceLock::new();

fn asset_meta_cache() -> &'static Mutex<HashMap<String, CachedAssetMeta>> {
    ASSET_META_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn static_mounts() -> &'static Mutex<Vec<(String, String)>> {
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
    if let Ok(mut mounts) = static_mounts().lock() {
        if !mounts
            .iter()
            .any(|(p, d)| p == &norm_prefix && d == &norm_dir)
        {
            mounts.push((norm_prefix, norm_dir));
        }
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
    let is_watch = crate::watch::watch_boot_id() > 0;

    if let Ok(guard) = asset_meta_cache().lock() {
        if let Some(meta) = guard.get(cache_key) {
            if !is_watch || (mtime.is_some() && meta.mtime == mtime) {
                return (meta.etag.clone(), meta.hash8.clone());
            }
        }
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

    let is_watch = crate::watch::watch_boot_id() > 0;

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

        if let Ok(guard) = asset_meta_cache().lock() {
            if let Some(meta) = guard.get(&cache_key) {
                if !is_watch || (mtime.is_some() && meta.mtime == mtime) {
                    return format!("{base_url}?v={}", meta.hash8);
                }
            }
        }

        if let Ok(bytes) = std::fs::read(&full_path) {
            let (_, hash8) = cached_asset_etag(&cache_key, mtime, &bytes);
            return format!("{base_url}?v={hash8}");
        }
    }

    // Fallback when asset does not exist yet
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

// ============================================================================
// Layer 3: `ob:cache` Thread-Safe Application KV Cache (with TTL & LRU Eviction)
// ============================================================================

struct CacheEntry {
    value: Arc<serde_json::Value>,
    expires_at: Option<Instant>,
    last_accessed: Instant,
}

struct CacheStore {
    entries: HashMap<String, CacheEntry>,
    max_entries: usize,
    hits: AtomicU64,
    misses: AtomicU64,
}

impl CacheStore {
    fn new() -> Self {
        Self {
            entries: HashMap::new(),
            max_entries: 10_000,
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
        }
    }

    fn purge_expired(&mut self, now: Instant) {
        self.entries
            .retain(|_, entry| entry.expires_at.map(|exp| exp > now).unwrap_or(true));
    }

    fn get_shared(&self, key: &str) -> Option<Arc<serde_json::Value>> {
        if let Some(entry) = self.entries.get(key) {
            if let Some(exp) = entry.expires_at {
                if exp <= Instant::now() {
                    self.misses.fetch_add(1, Ordering::Relaxed);
                    return None;
                }
            }
            self.hits.fetch_add(1, Ordering::Relaxed);
            return Some(Arc::clone(&entry.value));
        }
        self.misses.fetch_add(1, Ordering::Relaxed);
        None
    }

    #[allow(dead_code)]
    fn get(&mut self, key: &str) -> Option<serde_json::Value> {
        let now = Instant::now();
        if let Some(entry) = self.entries.get_mut(key) {
            if let Some(exp) = entry.expires_at {
                if exp <= now {
                    self.entries.remove(key);
                    self.misses.fetch_add(1, Ordering::Relaxed);
                    return None;
                }
            }
            entry.last_accessed = now;
            self.hits.fetch_add(1, Ordering::Relaxed);
            return Some((*entry.value).clone());
        }
        self.misses.fetch_add(1, Ordering::Relaxed);
        None
    }

    fn has(&self, key: &str) -> bool {
        if let Some(entry) = self.entries.get(key) {
            if let Some(exp) = entry.expires_at {
                if exp <= Instant::now() {
                    return false;
                }
            }
            return true;
        }
        false
    }

    fn set(&mut self, key: String, value: serde_json::Value, ttl_secs: Option<f64>) {
        let now = Instant::now();
        let expires_at = ttl_secs.and_then(|secs| {
            if secs > 0.0 && secs.is_finite() {
                Some(now + Duration::from_secs_f64(secs))
            } else {
                None
            }
        });

        if !self.entries.contains_key(&key) && self.entries.len() >= self.max_entries {
            self.purge_expired(now);
            while self.entries.len() >= self.max_entries && self.max_entries > 0 {
                if let Some(oldest_key) = self
                    .entries
                    .iter()
                    .min_by_key(|(_, e)| e.last_accessed)
                    .map(|(k, _)| k.clone())
                {
                    self.entries.remove(&oldest_key);
                } else {
                    break;
                }
            }
        }

        self.entries.insert(
            key,
            CacheEntry {
                value: Arc::new(value),
                expires_at,
                last_accessed: now,
            },
        );
    }

    fn delete(&mut self, key: &str) -> bool {
        self.entries.remove(key).is_some()
    }

    fn delete_prefix(&mut self, prefix: &str) -> usize {
        let before = self.entries.len();
        self.entries.retain(|k, _| !k.starts_with(prefix));
        before - self.entries.len()
    }

    fn clear(&mut self) {
        self.entries.clear();
    }
}

static APP_CACHE: OnceLock<RwLock<CacheStore>> = OnceLock::new();
static ACTIVE_DRIVER: OnceLock<RwLock<ExternalCacheDriver>> = OnceLock::new();

enum ExternalCacheDriver {
    Memory,
    Sqlite(Mutex<rusqlite::Connection>),
    Redis(Mutex<redis::Connection>),
}

impl ExternalCacheDriver {
    fn name(&self) -> &'static str {
        match self {
            Self::Memory => "memory",
            Self::Sqlite(_) => "sqlite",
            Self::Redis(_) => "redis",
        }
    }
}

fn active_driver() -> &'static RwLock<ExternalCacheDriver> {
    ACTIVE_DRIVER.get_or_init(|| RwLock::new(ExternalCacheDriver::Memory))
}

fn now_unix_secs() -> f64 {
    SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn open_sqlite_cache(path: &str) -> LuaResult<rusqlite::Connection> {
    let conn = if path == ":memory:" {
        rusqlite::Connection::open_in_memory()
    } else {
        let p = Path::new(path);
        if let Some(parent) = p.parent()
            && !parent.as_os_str().is_empty()
        {
            let _ = std::fs::create_dir_all(parent);
        }
        rusqlite::Connection::open(p)
    }
    .map_err(|e| mlua::Error::RuntimeError(format!("ob:cache sqlite('{path}'): {e}")))?;

    conn.execute_batch(
        "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;
         CREATE TABLE IF NOT EXISTS _orbita_cache (
             k TEXT PRIMARY KEY,
             v TEXT NOT NULL,
             expires_at REAL
         );
         CREATE INDEX IF NOT EXISTS idx_orbita_cache_exp ON _orbita_cache(expires_at);",
    )
    .map_err(|e| mlua::Error::RuntimeError(format!("ob:cache sqlite init: {e}")))?;
    Ok(conn)
}

fn cache_get_value(key: &str) -> LuaResult<Option<serde_json::Value>> {
    let drv = active_driver()
        .read()
        .map_err(|_| mlua::Error::RuntimeError("cache driver lock poisoned".into()))?;
    match &*drv {
        ExternalCacheDriver::Memory => {
            let store = app_cache()
                .read()
                .map_err(|_| mlua::Error::RuntimeError("cache lock poisoned".into()))?;
            Ok(store.get_shared(key).map(|v| (*v).clone()))
        }
        ExternalCacheDriver::Sqlite(conn_mx) => {
            let conn = conn_mx.lock().unwrap();
            let now = now_unix_secs();
            let mut stmt = conn
                .prepare_cached("SELECT v, expires_at FROM _orbita_cache WHERE k = ?1")
                .map_err(|e| mlua::Error::RuntimeError(format!("ob:cache sqlite get: {e}")))?;
            let row = stmt.query_row(rusqlite::params![key], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<f64>>(1)?))
            });
            match row {
                Ok((raw, exp)) => {
                    if let Some(e) = exp
                        && e <= now
                    {
                        let _ = conn.execute(
                            "DELETE FROM _orbita_cache WHERE k = ?1",
                            rusqlite::params![key],
                        );
                        return Ok(None);
                    }
                    let parsed: serde_json::Value = serde_json::from_str(&raw).map_err(|e| {
                        mlua::Error::RuntimeError(format!("ob:cache sqlite decode: {e}"))
                    })?;
                    Ok(Some(parsed))
                }
                Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
                Err(e) => Err(mlua::Error::RuntimeError(format!(
                    "ob:cache sqlite get: {e}"
                ))),
            }
        }
        ExternalCacheDriver::Redis(conn_mx) => {
            use redis::Commands;
            let mut conn = conn_mx.lock().unwrap();
            let raw: Option<String> = conn
                .get(key)
                .map_err(|e| mlua::Error::RuntimeError(format!("ob:cache redis get: {e}")))?;
            match raw {
                Some(s) => {
                    let parsed: serde_json::Value = serde_json::from_str(&s).map_err(|e| {
                        mlua::Error::RuntimeError(format!("ob:cache redis decode: {e}"))
                    })?;
                    Ok(Some(parsed))
                }
                None => Ok(None),
            }
        }
    }
}

fn cache_set_value(key: String, value: serde_json::Value, ttl: Option<f64>) -> LuaResult<()> {
    let drv = active_driver()
        .read()
        .map_err(|_| mlua::Error::RuntimeError("cache driver lock poisoned".into()))?;
    match &*drv {
        ExternalCacheDriver::Memory => {
            let mut store = app_cache()
                .write()
                .map_err(|_| mlua::Error::RuntimeError("cache lock poisoned".into()))?;
            store.set(key, value, ttl);
            Ok(())
        }
        ExternalCacheDriver::Sqlite(conn_mx) => {
            let conn = conn_mx.lock().unwrap();
            let raw = serde_json::to_string(&value)
                .map_err(|e| mlua::Error::RuntimeError(format!("ob:cache sqlite encode: {e}")))?;
            let exp = ttl.and_then(|s| {
                if s > 0.0 && s.is_finite() {
                    Some(now_unix_secs() + s)
                } else {
                    None
                }
            });
            conn.execute(
                "INSERT INTO _orbita_cache (k, v, expires_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(k) DO UPDATE SET v = excluded.v, expires_at = excluded.expires_at",
                rusqlite::params![key, raw, exp],
            )
            .map_err(|e| mlua::Error::RuntimeError(format!("ob:cache sqlite set: {e}")))?;
            Ok(())
        }
        ExternalCacheDriver::Redis(conn_mx) => {
            use redis::Commands;
            let mut conn = conn_mx.lock().unwrap();
            let raw = serde_json::to_string(&value)
                .map_err(|e| mlua::Error::RuntimeError(format!("ob:cache redis encode: {e}")))?;
            if let Some(secs) = ttl
                && secs > 0.0
                && secs.is_finite()
            {
                let _: () = conn.set_ex(&key, raw, secs.ceil() as u64).map_err(|e| {
                    mlua::Error::RuntimeError(format!("ob:cache redis set_ex: {e}"))
                })?;
            } else {
                let _: () = conn
                    .set(&key, raw)
                    .map_err(|e| mlua::Error::RuntimeError(format!("ob:cache redis set: {e}")))?;
            }
            Ok(())
        }
    }
}

fn cache_delete_key(key: &str) -> LuaResult<bool> {
    let drv = active_driver()
        .read()
        .map_err(|_| mlua::Error::RuntimeError("cache driver lock poisoned".into()))?;
    match &*drv {
        ExternalCacheDriver::Memory => {
            let mut store = app_cache()
                .write()
                .map_err(|_| mlua::Error::RuntimeError("cache lock poisoned".into()))?;
            Ok(store.delete(key))
        }
        ExternalCacheDriver::Sqlite(conn_mx) => {
            let conn = conn_mx.lock().unwrap();
            let n = conn
                .execute(
                    "DELETE FROM _orbita_cache WHERE k = ?1",
                    rusqlite::params![key],
                )
                .map_err(|e| mlua::Error::RuntimeError(format!("ob:cache sqlite del: {e}")))?;
            Ok(n > 0)
        }
        ExternalCacheDriver::Redis(conn_mx) => {
            use redis::Commands;
            let mut conn = conn_mx.lock().unwrap();
            let n: usize = conn
                .del(key)
                .map_err(|e| mlua::Error::RuntimeError(format!("ob:cache redis del: {e}")))?;
            Ok(n > 0)
        }
    }
}

fn cache_delete_prefix_keys(prefix: &str) -> LuaResult<usize> {
    let drv = active_driver()
        .read()
        .map_err(|_| mlua::Error::RuntimeError("cache driver lock poisoned".into()))?;
    match &*drv {
        ExternalCacheDriver::Memory => {
            let mut store = app_cache()
                .write()
                .map_err(|_| mlua::Error::RuntimeError("cache lock poisoned".into()))?;
            Ok(store.delete_prefix(prefix))
        }
        ExternalCacheDriver::Sqlite(conn_mx) => {
            let conn = conn_mx.lock().unwrap();
            let pattern = format!("{prefix}%");
            let n = conn
                .execute(
                    "DELETE FROM _orbita_cache WHERE k LIKE ?1",
                    rusqlite::params![pattern],
                )
                .map_err(|e| {
                    mlua::Error::RuntimeError(format!("ob:cache sqlite delete_prefix: {e}"))
                })?;
            Ok(n)
        }
        ExternalCacheDriver::Redis(conn_mx) => {
            use redis::Commands;
            let mut conn = conn_mx.lock().unwrap();
            let pattern = format!("{prefix}*");
            let keys: Vec<String> = conn
                .keys(&pattern)
                .map_err(|e| mlua::Error::RuntimeError(format!("ob:cache redis keys: {e}")))?;
            if keys.is_empty() {
                return Ok(0);
            }
            let n: usize = conn
                .del(keys)
                .map_err(|e| mlua::Error::RuntimeError(format!("ob:cache redis del: {e}")))?;
            Ok(n)
        }
    }
}

fn cache_clear_all() -> LuaResult<()> {
    let drv = active_driver()
        .read()
        .map_err(|_| mlua::Error::RuntimeError("cache driver lock poisoned".into()))?;
    match &*drv {
        ExternalCacheDriver::Memory => {
            let mut store = app_cache()
                .write()
                .map_err(|_| mlua::Error::RuntimeError("cache lock poisoned".into()))?;
            store.clear();
            Ok(())
        }
        ExternalCacheDriver::Sqlite(conn_mx) => {
            let conn = conn_mx.lock().unwrap();
            conn.execute("DELETE FROM _orbita_cache", [])
                .map_err(|e| mlua::Error::RuntimeError(format!("ob:cache sqlite clear: {e}")))?;
            Ok(())
        }
        ExternalCacheDriver::Redis(conn_mx) => {
            let mut conn = conn_mx.lock().unwrap();
            let _: () = redis::cmd("FLUSHDB")
                .query(&mut *conn)
                .map_err(|e| mlua::Error::RuntimeError(format!("ob:cache redis flushdb: {e}")))?;
            Ok(())
        }
    }
}

fn app_cache() -> &'static RwLock<CacheStore> {
    APP_CACHE.get_or_init(|| RwLock::new(CacheStore::new()))
}

pub fn build_cache_module(lua: &Lua) -> LuaResult<Table> {
    let t = lua.create_table()?;

    // cache.driver() -> "memory" | "sqlite" | "redis"
    t.set(
        "driver",
        lua.create_function(|_, ()| {
            let drv = active_driver()
                .read()
                .map_err(|_| mlua::Error::RuntimeError("cache driver lock poisoned".into()))?;
            Ok(drv.name())
        })?,
    )?;

    // cache.use("memory" | "sqlite" | "redis", opts?)
    t.set(
        "use",
        lua.create_function(|_, (driver, opts): (String, Option<Table>)| {
            let new_drv = match driver.trim().to_ascii_lowercase().as_str() {
                "memory" | "mem" => ExternalCacheDriver::Memory,
                "sqlite" | "solid" => {
                    let path = opts
                        .as_ref()
                        .and_then(|o| o.get::<String>("path").ok())
                        .unwrap_or_else(|| "storage/cache.db".to_string());
                    let conn = open_sqlite_cache(&path)?;
                    ExternalCacheDriver::Sqlite(Mutex::new(conn))
                }
                "redis" | "valkey" => {
                    let url = opts
                        .as_ref()
                        .and_then(|o| o.get::<String>("url").ok())
                        .or_else(|| std::env::var("REDIS_URL").ok())
                        .unwrap_or_else(|| "redis://127.0.0.1/".to_string());
                    let client = redis::Client::open(url.as_str()).map_err(|e| {
                        mlua::Error::RuntimeError(format!("ob:cache redis('{url}'): {e}"))
                    })?;
                    let conn = client.get_connection().map_err(|e| {
                        mlua::Error::RuntimeError(format!("ob:cache redis connect: {e}"))
                    })?;
                    ExternalCacheDriver::Redis(Mutex::new(conn))
                }
                other => {
                    return Err(mlua::Error::RuntimeError(format!(
                        "ob:cache unknown driver '{other}' (expected 'memory', 'sqlite', or 'redis')"
                    )));
                }
            };
            let mut drv = active_driver()
                .write()
                .map_err(|_| mlua::Error::RuntimeError("cache driver lock poisoned".into()))?;
            *drv = new_drv;
            Ok(true)
        })?,
    )?;

    // cache.get(key) -> value | nil
    t.set(
        "get",
        lua.create_function(|lua, key: String| match cache_get_value(&key)? {
            Some(v) => lua.to_value(&v),
            None => Ok(Value::Nil),
        })?,
    )?;

    // cache.set(key, value, ttl_seconds?) -> true
    t.set(
        "set",
        lua.create_function(|lua, (key, value, ttl): (String, Value, Option<f64>)| {
            if matches!(value, Value::Nil) {
                cache_delete_key(&key)?;
                return Ok(true);
            }
            let json_val: serde_json::Value = lua.from_value(value)?;
            cache_set_value(key, json_val, ttl)?;
            Ok(true)
        })?,
    )?;

    // cache.has(key) -> boolean
    t.set(
        "has",
        lua.create_function(|_, key: String| Ok(cache_get_value(&key)?.is_some()))?,
    )?;

    // cache.delete(key) -> boolean
    t.set(
        "delete",
        lua.create_function(|_, key: String| cache_delete_key(&key))?,
    )?;

    // cache.delete_prefix(prefix) -> integer (count deleted)
    t.set(
        "delete_prefix",
        lua.create_function(|_, prefix: String| cache_delete_prefix_keys(&prefix))?,
    )?;

    // cache.clear() -> nil
    t.set("clear", lua.create_function(|_, ()| cache_clear_all())?)?;

    // cache.remember(key, ttl_seconds, fn) -> value
    t.set(
        "remember",
        lua.create_function(
            |lua, (key, ttl, compute): (String, Option<f64>, Function)| {
                if let Some(v) = cache_get_value(&key)? {
                    return lua.to_value(&v);
                }

                let fresh: Value = compute.call(())?;
                if !matches!(fresh, Value::Nil) {
                    let json_val: serde_json::Value = lua.from_value(fresh.clone())?;
                    cache_set_value(key, json_val, ttl)?;
                }
                Ok(fresh)
            },
        )?,
    )?;

    // cache.configure({ max_entries = 10000 })
    t.set(
        "configure",
        lua.create_function(|_, opts: Table| {
            let mut store = app_cache()
                .write()
                .map_err(|_| mlua::Error::RuntimeError("cache lock poisoned".into()))?;
            if let Ok(max) = opts.get::<usize>("max_entries") {
                store.max_entries = max.max(1);
                while store.entries.len() > store.max_entries {
                    if let Some(oldest_key) = store
                        .entries
                        .iter()
                        .min_by_key(|(_, e)| e.last_accessed)
                        .map(|(k, _)| k.clone())
                    {
                        store.entries.remove(&oldest_key);
                    } else {
                        break;
                    }
                }
            }
            Ok(())
        })?,
    )?;

    // cache.stats() -> { size, max_entries, hits, misses, templates_cached, assets_cached }
    t.set(
        "stats",
        lua.create_function(|lua, ()| {
            let (size, max_entries, hits, misses) = {
                let mut store = app_cache()
                    .write()
                    .map_err(|_| mlua::Error::RuntimeError("cache lock poisoned".into()))?;
                store.purge_expired(Instant::now());
                (
                    store.entries.len(),
                    store.max_entries,
                    store.hits.load(Ordering::Relaxed),
                    store.misses.load(Ordering::Relaxed),
                )
            };
            let stats = lua.create_table()?;
            stats.set("size", size)?;
            stats.set("max_entries", max_entries)?;
            stats.set("hits", hits)?;
            stats.set("misses", misses)?;
            stats.set("templates_cached", template_cache_len())?;
            stats.set("assets_cached", asset_cache_len())?;
            Ok(stats)
        })?,
    )?;

    Ok(t)
}

#[allow(dead_code)]
pub fn read_file_mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok().and_then(|m| m.modified().ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn etag_matching_handles_weak_and_multi() {
        assert!(etag_matches("\"abc123\"", "\"abc123\""));
        assert!(etag_matches("W/\"abc123\"", "\"abc123\""));
        assert!(etag_matches("\"other\", \"abc123\"", "\"abc123\""));
        assert!(etag_matches("*", "\"abc123\""));
        assert!(!etag_matches("\"other\"", "\"abc123\""));
    }

    #[test]
    fn cache_store_ttl_prefix_and_lru_eviction() {
        let mut store = CacheStore::new();
        store.max_entries = 2;

        store.set(
            "user:1".into(),
            serde_json::json!({"name": "Ana"}),
            Some(60.0),
        );
        std::thread::sleep(Duration::from_millis(5));
        store.set(
            "user:2".into(),
            serde_json::json!({"name": "Bob"}),
            Some(60.0),
        );
        // Touch user:1 so user:2 becomes least recently used
        std::thread::sleep(Duration::from_millis(5));
        assert!(store.get("user:1").is_some());

        // Inserting user:3 should evict user:2 (LRU)
        store.set(
            "user:3".into(),
            serde_json::json!({"name": "Caio"}),
            Some(60.0),
        );
        assert!(store.has("user:1"));
        assert!(!store.has("user:2"));
        assert!(store.has("user:3"));

        // Prefix delete
        assert_eq!(store.delete_prefix("user:"), 2);
        assert_eq!(store.entries.len(), 0);

        // TTL expiration
        store.set("ephemeral".into(), serde_json::json!(42), Some(0.02));
        assert!(store.has("ephemeral"));
        std::thread::sleep(Duration::from_millis(30));
        assert!(!store.has("ephemeral"));
        assert!(store.get("ephemeral").is_none());
    }

    #[tokio::test]
    async fn end_to_end_three_layer_cache_in_runtime() {
        use crate::permissions::Permissions;
        use crate::runtime::OrbRuntime;

        let mut embedded = HashMap::new();
        embedded.insert(
            "public/styles.css".to_string(),
            b"body { color: #2563eb; }".to_vec(),
        );
        embedded.insert(
            "src/routes/index.html".to_string(),
            b"<link rel=\"stylesheet\" href=\"{{ asset('styles.css') }}\" /><h1>{{ title }}</h1>"
                .to_vec(),
        );
        embedded.insert(
            "src/routes/index.tyl".to_string(),
            br#"
            return {
                load = function(ctx)
                    return { title = ctx.query.t or "Home" }
                end
            }
            "#
            .to_vec(),
        );

        let rt = OrbRuntime::new(
            std::path::PathBuf::from("."),
            Permissions::allow_all(),
            Some(embedded),
            vec![],
        )
        .unwrap();

        let code = r#"
            local router = require("ob:router")
            local cache = require("ob:cache")
            local html = require("ob:html")

            cache.clear()
            local app = router.new()
                :static("/public", "public")
                :mount("/", "src/routes")

            -- Layer 1 + Layer 2 asset() helper in paired template
            local r1 = app:handle({ method = "GET", path = "/", query = { t = "Alpha" }, headers = {} })
            assert(r1.status == 200, "r1=" .. tostring(r1.status) .. " body=" .. tostring(r1.body))
            assert(r1.body:find("<h1>Alpha</h1>", 1, true) ~= nil)
            assert(r1.body:find("/public/styles.css?v=", 1, true) ~= nil)

            -- Same cached compiled template, different dynamic data!
            local r2 = app:handle({ method = "GET", path = "/", query = { t = "Beta" }, headers = {} })
            assert(r2.status == 200)
            assert(r2.body:find("<h1>Beta</h1>", 1, true) ~= nil)

            -- Layer 2: ETag + Cache-Control + 304 Not Modified
            local asset_url = html.asset("styles.css")
            assert(asset_url:find("^/public/styles%.css%?v=[0-9a-f]+$") ~= nil)
            local v_hash = asset_url:match("%?v=([0-9a-f]+)$")

            local s1 = app:handle({
                method = "GET",
                path = "/public/styles.css",
                query = { v = v_hash },
                headers = {}
            })
            assert(s1.status == 200)
            local etag = s1.headers["ETag"]
            assert(etag ~= nil and #etag > 4)
            assert(s1.headers["Cache-Control"] == "public, max-age=31536000, immutable")

            local s2 = app:handle({
                method = "GET",
                path = "/public/styles.css",
                query = { v = v_hash },
                headers = { ["If-None-Match"] = etag }
            })
            assert(s2.status == 304)
            assert(s2.body == "")

            -- Layer 3: ob:cache remember + prefix invalidation + stats
            local calls = 0
            local v1 = cache.remember("product:42", 60, function()
                calls = calls + 1
                return { id = 42, name = "Orbita Pro" }
            end)
            local v2 = cache.remember("product:42", 60, function()
                calls = calls + 1
                return { id = 42, name = "ShouldNotRun" }
            end)
            assert(calls == 1)
            assert(v1.name == "Orbita Pro" and v2.name == "Orbita Pro")

            cache.set("product:43", { id = 43 }, 60)
            local deleted = cache.delete_prefix("product:")
            assert(deleted == 2)
            assert(not cache.has("product:42"))

            local st = cache.stats()
            assert(st.templates_cached >= 1)
            assert(st.assets_cached >= 1)
            assert(st.hits >= 1)
        "#;

        rt.eval_source(code, "@cache_e2e_test").await.unwrap();
    }
}
