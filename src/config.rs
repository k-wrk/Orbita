use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct AppConfig {
    #[serde(default)]
    pub app: AppSection,
    #[serde(default)]
    pub server: ServerConfig,
    #[serde(default)]
    pub database: DatabaseConfig,
    #[serde(default)]
    pub cache: CacheConfig,
    #[serde(default)]
    pub mail: MailConfig,
    #[serde(default)]
    pub storage: StorageConfig,
    #[serde(default)]
    pub log: LogConfig,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AppSection {
    #[serde(default = "default_app_env")]
    pub env: String,
    #[serde(default)]
    pub secret: String,
    #[serde(default = "default_app_url")]
    pub url: String,
    #[serde(default = "default_app_locale")]
    pub locale: String,
    #[serde(default = "default_app_timezone")]
    pub timezone: String,
}

impl Default for AppSection {
    fn default() -> Self {
        Self {
            env: default_app_env(),
            secret: String::new(),
            url: default_app_url(),
            locale: default_app_locale(),
            timezone: default_app_timezone(),
        }
    }
}

fn default_app_env() -> String {
    "development".to_string()
}

fn default_app_url() -> String {
    "http://127.0.0.1:3000".to_string()
}

fn default_app_locale() -> String {
    "en".to_string()
}

fn default_app_timezone() -> String {
    "UTC".to_string()
}

#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Serialize)]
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

#[derive(Debug, Clone, Deserialize, Serialize)]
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

#[derive(Debug, Clone, Deserialize, Serialize)]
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

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct MailConfig {
    #[serde(default = "default_mail_driver")]
    pub driver: String,
    #[serde(default = "default_mail_host")]
    pub host: String,
    #[serde(default = "default_mail_port")]
    pub port: u16,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub pass: String,
    #[serde(default = "default_mail_from")]
    pub from: String,
}

impl Default for MailConfig {
    fn default() -> Self {
        Self {
            driver: default_mail_driver(),
            host: default_mail_host(),
            port: default_mail_port(),
            user: String::new(),
            pass: String::new(),
            from: default_mail_from(),
        }
    }
}

fn default_mail_driver() -> String {
    "log".to_string()
}

fn default_mail_host() -> String {
    "127.0.0.1".to_string()
}

fn default_mail_port() -> u16 {
    1025
}

fn default_mail_from() -> String {
    "noreply@orbita.local".to_string()
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct StorageConfig {
    #[serde(default = "default_storage_driver")]
    pub driver: String,
    #[serde(default = "default_storage_root")]
    pub root: String,
    #[serde(default)]
    pub bucket: String,
    #[serde(default)]
    pub region: String,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            driver: default_storage_driver(),
            root: default_storage_root(),
            bucket: String::new(),
            region: String::new(),
        }
    }
}

fn default_storage_driver() -> String {
    "local".to_string()
}

fn default_storage_root() -> String {
    "storage/uploads".to_string()
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct LogConfig {
    #[serde(default = "default_log_level")]
    pub level: String,
    #[serde(default = "default_log_format")]
    pub format: String,
}

impl Default for LogConfig {
    fn default() -> Self {
        Self {
            level: default_log_level(),
            format: default_log_format(),
        }
    }
}

fn default_log_level() -> String {
    "info".to_string()
}

fn default_log_format() -> String {
    "pretty".to_string()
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

/// Interpolates Spring Boot-style `${ENV_VAR}` and `${ENV_VAR:default}` placeholders inside a string.
pub fn interpolate_env_placeholders(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        if let Some(end) = after.find('}') {
            let expr = &after[..end];
            let (var_name, default_val) = match expr.split_once(':') {
                Some((k, d)) => (k.trim(), Some(d)),
                None => (expr.trim(), None),
            };
            if let Ok(val) = std::env::var(var_name)
                && !val.is_empty()
            {
                out.push_str(&val);
            } else if let Some(def) = default_val {
                out.push_str(def);
            }
            rest = &after[end + 1..];
        } else {
            out.push_str("${");
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn interpolate_toml_value(val: &mut toml::Value) {
    match val {
        toml::Value::String(s) => {
            if s.contains("${") {
                *s = interpolate_env_placeholders(s);
            }
        }
        toml::Value::Array(arr) => {
            for item in arr.iter_mut() {
                interpolate_toml_value(item);
            }
        }
        toml::Value::Table(tbl) => {
            for (_, v) in tbl.iter_mut() {
                interpolate_toml_value(v);
            }
        }
        _ => {}
    }
}

fn merge_toml_values(base: &mut toml::Value, overlay: toml::Value) {
    match (base, overlay) {
        (toml::Value::Table(base_map), toml::Value::Table(overlay_map)) => {
            for (k, v) in overlay_map {
                if let Some(existing) = base_map.get_mut(&k) {
                    merge_toml_values(existing, v);
                } else {
                    base_map.insert(k, v);
                }
            }
        }
        (base_slot, overlay_val) => {
            *base_slot = overlay_val;
        }
    }
}

fn resolve_config_root(project_dir: &Path) -> PathBuf {
    if project_dir.join("config.toml").is_file() || project_dir.join("config.local.toml").is_file() {
        return project_dir.to_path_buf();
    }
    if let Ok(cwd) = std::env::current_dir()
        && (cwd.join("config.toml").is_file() || cwd.join("config.local.toml").is_file())
    {
        return cwd;
    }
    project_dir.to_path_buf()
}

fn read_toml_file(path: &Path) -> Option<toml::Value> {
    if !path.is_file() {
        return None;
    }
    let raw = fs::read_to_string(path).ok()?;
    toml::from_str::<toml::Value>(&raw).ok()
}

fn profile_candidates(profile: &str) -> Vec<String> {
    let lower = profile.trim().to_ascii_lowercase();
    let mut out = Vec::new();
    if lower.is_empty() {
        return out;
    }
    out.push(lower.clone());
    match lower.as_str() {
        "development" => out.push("dev".to_string()),
        "dev" => out.push("development".to_string()),
        "production" => out.push("prod".to_string()),
        "prod" => out.push("production".to_string()),
        _ => {}
    }
    out
}

impl AppConfig {
    /// Spring Boot-style TOML profile loader with 12-Factor precedence:
    /// 1. OS Environment variables (`APP_ENV`, `APP_SECRET`, `HOST`, `PORT`, `DATABASE_URL`, etc.)
    /// 2. `config.local.toml` (gitignored local developer overrides & secrets)
    /// 3. `config.<profile>.toml` (e.g. `config.prod.toml`, `config.dev.toml`, `config.test.toml`)
    /// 4. `config.toml` (base config committed to Git, supporting `${ENV_VAR:default}`)
    /// 5. Built-in Orbita defaults
    pub fn load_merged_toml(project_dir: &Path) -> toml::Value {
        let root = resolve_config_root(project_dir);
        let mut merged = toml::Value::Table(toml::map::Map::new());

        // 1. Base: config.toml
        if let Some(base_val) = read_toml_file(&root.join("config.toml")) {
            merge_toml_values(&mut merged, base_val);
        }

        // Determine active profile (APP_ENV / ORBITA_ENV -> [app].env -> "development")
        let env_from_toml = merged
            .get("app")
            .and_then(|a| a.get("env"))
            .and_then(|e| e.as_str())
            .map(interpolate_env_placeholders);

        let active_profile = std::env::var("APP_ENV")
            .or_else(|_| std::env::var("ORBITA_ENV"))
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| env_from_toml.filter(|s| !s.trim().is_empty()))
            .unwrap_or_else(default_app_env);

        // 2. Profile overlay: config.<profile>.toml
        for cand in profile_candidates(&active_profile) {
            let p = root.join(format!("config.{cand}.toml"));
            if let Some(prof_val) = read_toml_file(&p) {
                merge_toml_values(&mut merged, prof_val);
                break;
            }
        }

        // 3. Local secret/dev overlay: config.local.toml (gitignored)
        if let Some(local_val) = read_toml_file(&root.join("config.local.toml")) {
            merge_toml_values(&mut merged, local_val);
        }

        // 4. Interpolate `${VAR}` and `${VAR:default}` placeholders across all strings
        interpolate_toml_value(&mut merged);

        merged
    }

    pub fn load(project_dir: &Path) -> Self {
        let merged = Self::load_merged_toml(project_dir);
        let mut cfg = merged.try_into::<AppConfig>().unwrap_or_default();

        // 5. Explicit 12-Factor environment variable overrides (highest precedence)
        if let Ok(v) = std::env::var("APP_ENV").or_else(|_| std::env::var("ORBITA_ENV"))
            && !v.trim().is_empty()
        {
            cfg.app.env = v;
        }
        if let Ok(v) = std::env::var("APP_SECRET")
            && !v.trim().is_empty()
        {
            cfg.app.secret = v;
        }
        if let Ok(v) = std::env::var("APP_URL")
            && !v.trim().is_empty()
        {
            cfg.app.url = v;
        }
        if let Ok(v) = std::env::var("APP_LOCALE")
            && !v.trim().is_empty()
        {
            cfg.app.locale = v;
        }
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
        if let Ok(db) = std::env::var("ORBITA_DB").or_else(|_| std::env::var("DATABASE_URL"))
            && !db.trim().is_empty()
        {
            cfg.database.path = db;
        }
        if let Ok(driver) =
            std::env::var("ORBITA_CACHE_DRIVER").or_else(|_| std::env::var("CACHE_DRIVER"))
            && !driver.trim().is_empty()
        {
            cfg.cache.driver = driver;
        }
        if let Ok(redis_url) = std::env::var("REDIS_URL")
            && !redis_url.trim().is_empty()
        {
            cfg.cache.url = redis_url;
        }
        if let Ok(v) = std::env::var("MAIL_DRIVER")
            && !v.trim().is_empty()
        {
            cfg.mail.driver = v;
        }
        if let Ok(v) = std::env::var("MAIL_HOST")
            && !v.trim().is_empty()
        {
            cfg.mail.host = v;
        }
        if let Ok(v) = std::env::var("MAIL_PORT")
            && let Ok(port_num) = v.trim().parse::<u16>()
        {
            cfg.mail.port = port_num;
        }
        if let Ok(v) = std::env::var("MAIL_USER")
            && !v.trim().is_empty()
        {
            cfg.mail.user = v;
        }
        if let Ok(v) = std::env::var("MAIL_PASS")
            && !v.trim().is_empty()
        {
            cfg.mail.pass = v;
        }
        if let Ok(v) = std::env::var("MAIL_FROM")
            && !v.trim().is_empty()
        {
            cfg.mail.from = v;
        }
        if let Ok(v) = std::env::var("LOG_LEVEL")
            && !v.trim().is_empty()
        {
            cfg.log.level = v;
        }
        if let Ok(v) = std::env::var("LOG_FORMAT")
            && !v.trim().is_empty()
        {
            cfg.log.format = v;
        }

        cfg
    }

    pub fn is_prod(&self) -> bool {
        self.app.env.eq_ignore_ascii_case("production")
            || self.app.env.eq_ignore_ascii_case("prod")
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
        assert_eq!(parsed.app.env, "development");
        assert_eq!(parsed.mail.driver, "log");
        assert_eq!(parsed.storage.driver, "local");
    }

    #[test]
    fn interpolates_spring_boot_env_placeholders() {
        assert_eq!(
            interpolate_env_placeholders("${__ORBITA_UNSET_VAR_XYZ__:fallback-value}"),
            "fallback-value"
        );
        assert_eq!(
            interpolate_env_placeholders("http://${__ORBITA_UNSET_HOST__:localhost}:3000"),
            "http://localhost:3000"
        );
        assert_eq!(
            interpolate_env_placeholders("${__ORBITA_UNSET_NO_DEFAULT__}"),
            ""
        );
    }

    #[test]
    fn merges_base_profile_and_local_toml_files() {
        let dir = std::env::temp_dir().join("orbita_config_profiles_test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        fs::write(
            dir.join("config.toml"),
            r#"
[app]
env = "dev"
url = "${__ORBITA_UNSET_URL__:http://127.0.0.1:3000}"

[database]
url = "storage/base.db"

[mail]
driver = "log"
from = "base@orbita.dev"
"#,
        )
        .unwrap();

        fs::write(
            dir.join("config.dev.toml"),
            r#"
[database]
url = "storage/dev.db"

[log]
level = "debug"
"#,
        )
        .unwrap();

        fs::write(
            dir.join("config.local.toml"),
            r#"
[app]
secret = "local-super-secret"

[mail]
pass = "smtp-local-pass"
"#,
        )
        .unwrap();

        let cfg = AppConfig::load(&dir);
        assert_eq!(cfg.app.url, "http://127.0.0.1:3000");
        assert_eq!(cfg.app.secret, "local-super-secret");
        assert_eq!(cfg.database.path, "storage/dev.db");
        assert_eq!(cfg.mail.driver, "log");
        assert_eq!(cfg.mail.from, "base@orbita.dev");
        assert_eq!(cfg.mail.pass, "smtp-local-pass");
        assert_eq!(cfg.log.level, "debug");

        let _ = fs::remove_dir_all(&dir);
    }
}
