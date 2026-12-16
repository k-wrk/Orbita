use std::collections::HashMap;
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
    pub mongo: MongoConfig,
    #[serde(default)]
    pub cache: CacheConfig,
    #[serde(default)]
    pub queue: crate::queue_config::QueueConfig,
    #[serde(default)]
    pub mail: MailConfig,
    #[serde(default)]
    pub storage: StorageConfig,
    #[serde(default)]
    pub log: LogConfig,
    #[serde(default)]
    pub admin: AdminConfig,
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
    #[serde(default)]
    pub tls_cert: String,
    #[serde(default)]
    pub tls_key: String,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            host: default_host(),
            port: default_port(),
            tls_cert: String::new(),
            tls_key: String::new(),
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

/// MongoDB connection settings (used by the `ob:mongo` module).
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct MongoConfig {
    /// Full MongoDB URI, e.g. `mongodb://127.0.0.1:27017/orbita`.
    #[serde(default = "default_mongo_url", alias = "path")]
    pub url: String,
    /// Number of driver threads backing the connection pool.
    #[serde(default = "default_mongo_pool_size")]
    pub pool_size: usize,
}

impl Default for MongoConfig {
    fn default() -> Self {
        Self {
            url: default_mongo_url(),
            pool_size: default_mongo_pool_size(),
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
pub struct AdminConfig {
    #[serde(default = "default_admin_theme")]
    pub theme: String,
    #[serde(default)]
    pub accent: String,
    #[serde(default)]
    pub title: String,
}

impl Default for AdminConfig {
    fn default() -> Self {
        Self {
            theme: default_admin_theme(),
            accent: String::new(),
            title: String::new(),
        }
    }
}

fn default_admin_theme() -> String {
    "auto".to_string()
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

fn default_mongo_url() -> String {
    "mongodb://127.0.0.1:27017/orbita".to_string()
}

fn default_mongo_pool_size() -> usize {
    4
}

/// Parses a `.env` file (`KEY=VALUE`, optional `export `, `#` comments, single/double quotes).
pub fn parse_dotenv(raw: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let stripped = trimmed
            .strip_prefix("export ")
            .map(str::trim)
            .unwrap_or(trimmed);
        let Some((k, v)) = stripped.split_once('=') else {
            continue;
        };
        let key = k.trim();
        if key.is_empty() {
            continue;
        }
        let mut val = v.trim();
        if (val.starts_with('"') && val.ends_with('"') && val.len() >= 2)
            || (val.starts_with('\'') && val.ends_with('\'') && val.len() >= 2)
        {
            val = &val[1..val.len() - 1];
        } else if let Some((before_comment, _)) = val.split_once(" #") {
            val = before_comment.trim();
        }
        map.insert(key.to_string(), val.to_string());
    }
    map
}

/// Loads `.env` from `project_dir` (or current working directory) if present.
pub fn load_dotenv_map(project_dir: &Path) -> HashMap<String, String> {
    let p = project_dir.join(".env");
    if p.is_file()
        && let Ok(raw) = fs::read_to_string(&p)
    {
        return parse_dotenv(&raw);
    }
    if let Ok(cwd) = std::env::current_dir() {
        let cwd_env = cwd.join(".env");
        if cwd_env.is_file()
            && let Ok(raw) = fs::read_to_string(&cwd_env)
        {
            return parse_dotenv(&raw);
        }
    }
    HashMap::new()
}

static DATABASE_OVERRIDE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Forces `[database].path` for this process, above env vars and files (`ob test --database`).
pub fn set_database_override(url: Option<String>) {
    *DATABASE_OVERRIDE.lock().unwrap_or_else(|e| e.into_inner()) = url;
}

static PROFILE_DEFAULT: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// The environment profile to use when neither `APP_ENV` nor `ORBITA_ENV` is set. It outranks
/// `[app].env` of the files, whose usual value is `${APP_ENV:development}`. `ob test` sets `test`.
pub fn set_profile_default(profile: Option<String>) {
    *PROFILE_DEFAULT.lock().unwrap_or_else(|e| e.into_inner()) = profile;
}

fn profile_default() -> Option<String> {
    PROFILE_DEFAULT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// `postgres://user:secret@host/db` becomes `postgres://host/db`: safe to print.
pub fn redact_database_url(url: &str) -> String {
    match url.split_once("://") {
        Some((scheme, rest)) => {
            let host_and_path = rest.rsplit_once('@').map_or(rest, |(_, h)| h);
            format!("{scheme}://{host_and_path}")
        }
        None => url.to_string(),
    }
}

/// Looks up an environment variable with precedence: OS env var -> `.env` file (if present).
pub fn lookup_env(key: &str, dotenv: &HashMap<String, String>) -> Option<String> {
    if let Ok(val) = std::env::var(key)
        && !val.trim().is_empty()
    {
        return Some(val);
    }
    dotenv.get(key).filter(|v| !v.trim().is_empty()).cloned()
}

/// Interpolates Spring Boot-style `${ENV_VAR}` and `${ENV_VAR:default}` placeholders inside a string,
/// checking OS environment variables first and `.env` second.
pub fn interpolate_env_placeholders_with(input: &str, dotenv: &HashMap<String, String>) -> String {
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
            if let Some(val) = lookup_env(var_name, dotenv) {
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

#[cfg(test)]
pub fn interpolate_env_placeholders(input: &str) -> String {
    interpolate_env_placeholders_with(input, &HashMap::new())
}

fn interpolate_toml_value(val: &mut toml::Value, dotenv: &HashMap<String, String>) {
    match val {
        toml::Value::String(s) => {
            if s.contains("${") {
                *s = interpolate_env_placeholders_with(s, dotenv);
            }
        }
        toml::Value::Array(arr) => {
            for item in arr.iter_mut() {
                interpolate_toml_value(item, dotenv);
            }
        }
        toml::Value::Table(tbl) => {
            for (_, v) in tbl.iter_mut() {
                interpolate_toml_value(v, dotenv);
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
    if project_dir.join("config.toml").is_file() || project_dir.join("config.local.toml").is_file()
    {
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
    /// Spring Boot-style TOML profile loader with strict precedence:
    /// 1. OS Environment variables (`APP_ENV`, `APP_SECRET`, `HOST`, `PORT`, `DATABASE_URL`, etc.)
    /// 2. `.env` file (optional — if present, fills vars not already set by the OS)
    /// 3. `config.local.toml` (gitignored local developer overrides & secrets)
    /// 4. `config.<profile>.toml` (e.g. `config.prod.toml`, `config.dev.toml`, `config.test.toml`)
    /// 5. `config.toml` (base config committed to Git, supporting `${ENV_VAR:default}`)
    /// 6. Built-in Orbita defaults
    pub fn load_merged_toml(project_dir: &Path) -> toml::Value {
        let root = resolve_config_root(project_dir);
        let dotenv = load_dotenv_map(&root);
        let mut merged = toml::Value::Table(toml::map::Map::new());

        // 1. Base: config.toml
        if let Some(base_val) = read_toml_file(&root.join("config.toml")) {
            merge_toml_values(&mut merged, base_val);
        }

        // Determine active profile (OS env / .env -> [app].env -> "development")
        let env_from_toml = merged
            .get("app")
            .and_then(|a| a.get("env"))
            .and_then(|e| e.as_str())
            .map(|s| interpolate_env_placeholders_with(s, &dotenv));

        let active_profile = lookup_env("APP_ENV", &dotenv)
            .or_else(|| lookup_env("ORBITA_ENV", &dotenv))
            .or_else(profile_default)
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

        // 4. Interpolate `${VAR}` and `${VAR:default}` placeholders (OS env -> .env -> default)
        interpolate_toml_value(&mut merged, &dotenv);

        merged
    }

    /// The environment name in force and the `config.<profile>.toml` that supplies it, if one exists.
    pub fn active_profile(project_dir: &Path) -> (String, Option<String>) {
        let root = resolve_config_root(project_dir);
        let env = Self::load(project_dir).app.env;
        let file = profile_candidates(&env)
            .into_iter()
            .map(|c| format!("config.{c}.toml"))
            .find(|f| root.join(f).is_file());
        (env, file)
    }

    pub fn load(project_dir: &Path) -> Self {
        let root = resolve_config_root(project_dir);
        let dotenv = load_dotenv_map(&root);
        let merged = Self::load_merged_toml(project_dir);
        let mut cfg = merged.try_into::<AppConfig>().unwrap_or_default();

        // 5. Explicit environment variable overrides (OS env -> .env)
        if let Some(v) = lookup_env("APP_ENV", &dotenv)
            .or_else(|| lookup_env("ORBITA_ENV", &dotenv))
            .or_else(profile_default)
        {
            cfg.app.env = v;
        }
        if let Some(v) = lookup_env("APP_SECRET", &dotenv) {
            cfg.app.secret = v;
        }
        if let Some(v) = lookup_env("APP_URL", &dotenv) {
            cfg.app.url = v;
        }
        if let Some(v) = lookup_env("APP_LOCALE", &dotenv) {
            cfg.app.locale = v;
        }
        if let Some(h) = lookup_env("HOST", &dotenv) {
            cfg.server.host = h;
        }
        if let Some(p) = lookup_env("PORT", &dotenv)
            && let Ok(port_num) = p.trim().parse::<u16>()
        {
            cfg.server.port = port_num;
        }
        if let Some(db) =
            lookup_env("ORBITA_DB", &dotenv).or_else(|| lookup_env("DATABASE_URL", &dotenv))
        {
            cfg.database.path = db;
        }
        if let Some(forced) = DATABASE_OVERRIDE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            cfg.database.path = forced;
        }
        if let Some(url) =
            lookup_env("MONGODB_URL", &dotenv).or_else(|| lookup_env("ORBITA_MONGO", &dotenv))
        {
            cfg.mongo.url = url;
        }
        if let Some(size) = lookup_env("MONGODB_POOL_SIZE", &dotenv)
            && let Ok(n) = size.trim().parse::<usize>()
        {
            cfg.mongo.pool_size = n.max(1);
        }
        if let Some(driver) = lookup_env("ORBITA_CACHE_DRIVER", &dotenv)
            .or_else(|| lookup_env("CACHE_DRIVER", &dotenv))
        {
            cfg.cache.driver = driver;
        }
        if let Some(redis_url) = lookup_env("REDIS_URL", &dotenv) {
            cfg.cache.url = redis_url;
        }
        if let Some(v) = lookup_env("MAIL_DRIVER", &dotenv) {
            cfg.mail.driver = v;
        }
        if let Some(v) = lookup_env("MAIL_HOST", &dotenv) {
            cfg.mail.host = v;
        }
        if let Some(v) = lookup_env("MAIL_PORT", &dotenv)
            && let Ok(port_num) = v.trim().parse::<u16>()
        {
            cfg.mail.port = port_num;
        }
        if let Some(v) = lookup_env("MAIL_USER", &dotenv) {
            cfg.mail.user = v;
        }
        if let Some(v) = lookup_env("MAIL_PASS", &dotenv) {
            cfg.mail.pass = v;
        }
        if let Some(v) = lookup_env("MAIL_FROM", &dotenv) {
            cfg.mail.from = v;
        }
        if let Some(v) = lookup_env("LOG_LEVEL", &dotenv) {
            cfg.log.level = v;
        }
        if let Some(v) = lookup_env("LOG_FORMAT", &dotenv) {
            cfg.log.format = v;
        }

        cfg
    }

    pub fn is_prod(&self) -> bool {
        self.app.env.eq_ignore_ascii_case("production") || self.app.env.eq_ignore_ascii_case("prod")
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

        // Now add `.env` — it must take precedence over `config.local.toml`!
        fs::write(
            dir.join(".env"),
            "# comment\nAPP_SECRET=\"dotenv-secret-wins\"\nexport MAIL_PORT=2525\n",
        )
        .unwrap();
        let cfg_env = AppConfig::load(&dir);
        assert_eq!(cfg_env.app.secret, "dotenv-secret-wins");
        assert_eq!(cfg_env.mail.port, 2525);

        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod redact_tests {
    use super::redact_database_url;

    #[test]
    fn credentials_are_removed_from_printed_urls() {
        assert_eq!(
            redact_database_url("postgres://user:s3cret@db.example.com:5432/app"),
            "postgres://db.example.com:5432/app"
        );
        assert_eq!(
            redact_database_url("mysql://127.0.0.1/app"),
            "mysql://127.0.0.1/app"
        );
        assert_eq!(redact_database_url("storage/test.db"), "storage/test.db");
        // An `@` in the password must not leak the tail of it.
        assert_eq!(
            redact_database_url("postgres://u:p@ss@h/db"),
            "postgres://h/db"
        );
    }
}
