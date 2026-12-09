use std::fs;
use std::path::Path;

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize, Default)]
pub struct AppConfig {
    #[serde(default)]
    pub server: ServerConfig,
    #[serde(default)]
    pub database: DatabaseConfig,
    #[serde(default)]
    pub cache: CacheConfig,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize)]
pub struct CacheConfig {
    #[serde(default = "default_cache_driver")]
    pub driver: String,
    #[serde(default = "default_cache_path")]
    pub path: String,
    #[serde(default = "default_redis_url")]
    pub url: String,
    #[serde(default = "default_cache_max_entries")]
    pub max_entries: usize,
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            driver: default_cache_driver(),
            path: default_cache_path(),
            url: default_redis_url(),
            max_entries: default_cache_max_entries(),
        }
    }
}

fn default_cache_driver() -> String {
    "memory".to_string()
}

fn default_cache_path() -> String {
    "storage/cache.db".to_string()
}

fn default_redis_url() -> String {
    "redis://127.0.0.1/".to_string()
}

fn default_cache_max_entries() -> usize {
    10_000
}

#[derive(Debug, Clone, Deserialize)]
pub struct ServerConfig {
    #[serde(default = "default_host")]
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            host: default_host(),
            port: default_port(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct DatabaseConfig {
    #[serde(default = "default_db_path", alias = "url")]
    pub path: String,
}

impl Default for DatabaseConfig {
    fn default() -> Self {
        Self {
            path: default_db_path(),
        }
    }
}

fn default_host() -> String {
    "127.0.0.1".to_string()
}

fn default_port() -> u16 {
    3000
}

fn default_db_path() -> String {
    "storage/app.db".to_string()
}

impl AppConfig {
    /// Carrega `config.toml` do diretório atual (ou `project_dir`) com precedência 12-Factor:
    /// 1. Variáveis de ambiente (`HOST`, `PORT`, `ORBITA_DB`)
    /// 2. `config.toml` (se existir)
    /// 3. Defaults (`127.0.0.1:3000`, `storage/app.db`)
    pub fn load(project_dir: &Path) -> Self {
        let mut cfg = Self::load_raw_toml(project_dir)
            .and_then(|raw| toml::from_str::<AppConfig>(&raw).ok())
            .unwrap_or_default();

        if let Ok(h) = std::env::var("HOST")
            && !h.trim().is_empty()
        {
            cfg.server.host = h;
        }
        if let Ok(p) = std::env::var("PORT")
            && let Ok(port_num) = p.trim().parse::<u16>()
        {
            cfg.server.port = port_num;
        }
        if let Ok(db) = std::env::var("ORBITA_DB")
            .or_else(|_| std::env::var("DATABASE_URL"))
            && !db.trim().is_empty()
        {
            cfg.database.path = db;
        }
        if let Ok(driver) = std::env::var("ORBITA_CACHE_DRIVER")
            && !driver.trim().is_empty()
        {
            cfg.cache.driver = driver;
        }
        if let Ok(redis_url) = std::env::var("REDIS_URL")
            && !redis_url.trim().is_empty()
        {
            cfg.cache.url = redis_url;
        }

        cfg
    }

    pub fn load_raw_toml(project_dir: &Path) -> Option<String> {
        let cwd_cfg = std::env::current_dir()
            .ok()
            .map(|d| d.join("config.toml"));
        if let Some(p) = cwd_cfg
            && p.is_file()
            && let Ok(s) = fs::read_to_string(p)
        {
            return Some(s);
        }
        let proj_cfg = project_dir.join("config.toml");
        if proj_cfg.is_file() {
            return fs::read_to_string(proj_cfg).ok();
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_config_toml_with_defaults() {
        let parsed: AppConfig = toml::from_str(
            r#"
[server]
port = 8080

[database]
path = "storage/prod.db"
"#,
        )
        .unwrap();
        assert_eq!(parsed.server.host, "127.0.0.1");
        assert_eq!(parsed.server.port, 8080);
        assert_eq!(parsed.database.path, "storage/prod.db");
    }
}
