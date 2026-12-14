use super::*;

// ============================================================================
// Layer 3: `ob:cache` Thread-Safe Application KV Cache (with TTL & LRU Eviction)
// ============================================================================

pub(super) struct CacheEntry {
    pub(super) value: Arc<serde_json::Value>,
    pub(super) expires_at: Option<Instant>,
    pub(super) last_accessed: Instant,
}

pub(super) struct CacheStore {
    pub(super) entries: HashMap<String, CacheEntry>,
    pub(super) max_entries: usize,
    pub(super) hits: AtomicU64,
    pub(super) misses: AtomicU64,
}

impl CacheStore {
    pub(super) fn new() -> Self {
        Self {
            entries: HashMap::new(),
            max_entries: 10_000,
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
        }
    }

    pub(super) fn purge_expired(&mut self, now: Instant) {
        self.entries
            .retain(|_, entry| entry.expires_at.map(|exp| exp > now).unwrap_or(true));
    }

    pub(super) fn get_shared(&self, key: &str) -> Option<Arc<serde_json::Value>> {
        if let Some(entry) = self.entries.get(key) {
            if let Some(exp) = entry.expires_at
                && exp <= Instant::now()
            {
                self.misses.fetch_add(1, Ordering::Relaxed);
                return None;
            }
            self.hits.fetch_add(1, Ordering::Relaxed);
            return Some(Arc::clone(&entry.value));
        }
        self.misses.fetch_add(1, Ordering::Relaxed);
        None
    }

    #[cfg(test)]
    pub(super) fn has(&self, key: &str) -> bool {
        if let Some(entry) = self.entries.get(key) {
            if let Some(exp) = entry.expires_at
                && exp <= Instant::now()
            {
                return false;
            }
            return true;
        }
        false
    }

    #[allow(dead_code)]
    pub(super) fn get(&mut self, key: &str) -> Option<serde_json::Value> {
        let now = Instant::now();
        if let Some(entry) = self.entries.get_mut(key) {
            if let Some(exp) = entry.expires_at
                && exp <= now
            {
                self.entries.remove(key);
                self.misses.fetch_add(1, Ordering::Relaxed);
                return None;
            }
            entry.last_accessed = now;
            self.hits.fetch_add(1, Ordering::Relaxed);
            return Some((*entry.value).clone());
        }
        self.misses.fetch_add(1, Ordering::Relaxed);
        None
    }

    pub(super) fn set(&mut self, key: String, value: serde_json::Value, ttl_secs: Option<f64>) {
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

    pub(super) fn delete(&mut self, key: &str) -> bool {
        self.entries.remove(key).is_some()
    }

    pub(super) fn delete_prefix(&mut self, prefix: &str) -> usize {
        let before = self.entries.len();
        self.entries.retain(|k, _| !k.starts_with(prefix));
        before - self.entries.len()
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
    }
}

pub(super) static APP_CACHE: OnceLock<RwLock<CacheStore>> = OnceLock::new();

pub(super) static ACTIVE_DRIVER: OnceLock<RwLock<ExternalCacheDriver>> = OnceLock::new();

pub(super) enum ExternalCacheDriver {
    Memory,
    Sqlite(Mutex<rusqlite::Connection>),
    #[cfg(feature = "redis")]
    Redis(Mutex<redis::Connection>),
}

impl ExternalCacheDriver {
    pub(super) fn name(&self) -> &'static str {
        match self {
            Self::Memory => "memory",
            Self::Sqlite(_) => "sqlite",
            #[cfg(feature = "redis")]
            Self::Redis(_) => "redis",
        }
    }
}

pub(super) fn active_driver() -> &'static RwLock<ExternalCacheDriver> {
    ACTIVE_DRIVER.get_or_init(|| RwLock::new(ExternalCacheDriver::Memory))
}

pub(super) fn now_unix_secs() -> f64 {
    SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub(super) fn open_sqlite_cache(path: &str) -> LuaResult<rusqlite::Connection> {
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

pub(super) fn cache_get_value(key: &str) -> LuaResult<Option<serde_json::Value>> {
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
        #[cfg(feature = "redis")]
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

pub(super) fn cache_set_value(
    key: String,
    value: serde_json::Value,
    ttl: Option<f64>,
) -> LuaResult<()> {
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
        #[cfg(feature = "redis")]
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

pub(super) fn cache_delete_key(key: &str) -> LuaResult<bool> {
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
        #[cfg(feature = "redis")]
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

pub(super) fn cache_delete_prefix_keys(prefix: &str) -> LuaResult<usize> {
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
        #[cfg(feature = "redis")]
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

pub(super) fn cache_clear_all() -> LuaResult<()> {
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
        #[cfg(feature = "redis")]
        ExternalCacheDriver::Redis(conn_mx) => {
            let mut conn = conn_mx.lock().unwrap();
            let _: () = redis::cmd("FLUSHDB")
                .query(&mut *conn)
                .map_err(|e| mlua::Error::RuntimeError(format!("ob:cache redis flushdb: {e}")))?;
            Ok(())
        }
    }
}

pub(super) fn app_cache() -> &'static RwLock<CacheStore> {
    APP_CACHE.get_or_init(|| RwLock::new(CacheStore::new()))
}
