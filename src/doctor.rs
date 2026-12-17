//! `ob doctor`: answers "is this project's environment sane?".
//!
//! Every check is a small function returning [`Check`]s, so each can be tested on its own.
//! A `Fail` makes the command exit non-zero; a `Warn` only does with `--strict`.

use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;

use crate::config::AppConfig;
use crate::lockfile::Lockfile;
use crate::manifest::Manifest;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ok,
    Warn,
    Fail,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Check {
    pub name: &'static str,
    pub status: Status,
    pub message: String,
}

impl Check {
    fn ok(name: &'static str, message: impl Into<String>) -> Self {
        Check {
            name,
            status: Status::Ok,
            message: message.into(),
        }
    }
    fn warn(name: &'static str, message: impl Into<String>) -> Self {
        Check {
            name,
            status: Status::Warn,
            message: message.into(),
        }
    }
    fn fail(name: &'static str, message: impl Into<String>) -> Self {
        Check {
            name,
            status: Status::Fail,
            message: message.into(),
        }
    }
}

/// Runs every check against the project in `project_dir`.
pub fn run_checks(project_dir: &Path) -> Vec<Check> {
    let mut out = Vec::new();
    out.extend(check_manifest(project_dir));
    out.extend(check_orbita_version(project_dir));
    out.extend(check_config_files(project_dir));
    out.extend(check_config_schema(project_dir));
    let cfg = AppConfig::load(project_dir);
    out.push(Check::ok(
        "environment",
        format!("APP_ENV = {}", cfg.app.env),
    ));
    out.extend(check_entry_point(project_dir));
    out.extend(check_production(&cfg, project_uses_auth(project_dir)));
    let db_reachable = check_database(project_dir, &cfg, &mut out);
    check_services(project_dir, &cfg, &mut out);
    if db_reachable {
        out.extend(check_migrations(project_dir));
        out.extend(check_seeds(project_dir));
    }
    out.extend(check_lockfile(project_dir));
    out.extend(check_permissions(project_dir));
    out.extend(check_tls(project_dir, &cfg));
    out.push(check_port(&cfg));
    out.extend(check_gitignore(project_dir));
    out.extend(check_agent_ignore(project_dir));
    out
}

fn check_permissions(project_dir: &Path) -> Vec<Check> {
    let Ok(manifest) = Manifest::load(project_dir) else {
        return Vec::new();
    };
    let Some(pcfg) = manifest.permissions else {
        return Vec::new();
    };
    if pcfg.allow_all || pcfg.net.is_some() {
        return Vec::new();
    }
    let derived = crate::manifest::derive_net_from_config(project_dir);
    let summary = if derived.is_empty() {
        "none".to_string()
    } else {
        derived.join(", ")
    };
    vec![Check::ok(
        "permissions",
        format!("network hosts derived from config: {summary}"),
    )]
}

fn check_tls(project_dir: &Path, cfg: &AppConfig) -> Vec<Check> {
    let cert_s = cfg.server.tls_cert.trim();
    let key_s = cfg.server.tls_key.trim();
    if cert_s.is_empty() && key_s.is_empty() {
        return Vec::new();
    }
    if cert_s.is_empty() || key_s.is_empty() {
        return vec![Check::fail(
            "tls",
            "both [server].tls_cert and [server].tls_key must be set together",
        )];
    }
    let resolve = |s: &str| {
        let p = PathBuf::from(s);
        if p.is_absolute() {
            p
        } else {
            project_dir.join(p)
        }
    };
    let cert_p = resolve(cert_s);
    let key_p = resolve(key_s);
    match crate::runtime::stdlib::http::tls::validate_tls_files(&cert_p, &key_p) {
        Ok(n) => vec![Check::ok(
            "tls",
            format!("loaded {n} PEM certificate(s) from {cert_s}"),
        )],
        Err(e) => vec![Check::fail("tls", format!("{e:#}"))],
    }
}

/// The exit status `ob doctor` should use for these results.
pub fn exit_failed(checks: &[Check], strict: bool) -> bool {
    checks.iter().any(|c| match c.status {
        Status::Fail => true,
        Status::Warn => strict,
        Status::Ok => false,
    })
}

pub fn format_report(checks: &[Check]) -> String {
    format_report_with(checks, &crate::style::Style::stdout())
}

/// `format_report` with the colors decided by the caller.
pub fn format_report_with(checks: &[Check], st: &crate::style::Style) -> String {
    let width = checks.iter().map(|c| c.name.len()).max().unwrap_or(0);
    let mut out = String::new();
    for c in checks {
        let mark = match c.status {
            Status::Ok => st.green("ok  "),
            Status::Warn => st.bold_yellow("warn"),
            Status::Fail => st.bold_red("FAIL"),
        };
        let message = match c.status {
            Status::Ok => st.dim(&c.message),
            Status::Warn => st.yellow(&c.message),
            Status::Fail => st.red(&c.message),
        };
        out.push_str(&format!("[{mark}] {:<width$}  {message}\n", c.name));
    }
    let (w, f) = (
        checks.iter().filter(|c| c.status == Status::Warn).count(),
        checks.iter().filter(|c| c.status == Status::Fail).count(),
    );
    let failed = if f > 0 {
        st.bold_red(format!("{f} failed"))
    } else {
        format!("{f} failed")
    };
    let warnings = if w > 0 {
        st.bold_yellow(format!("{w} warning(s)"))
    } else {
        format!("{w} warning(s)")
    };
    out.push_str(&format!(
        "\n{} check(s): {failed}, {warnings}.\n",
        checks.len()
    ));
    out
}

fn check_manifest(dir: &Path) -> Vec<Check> {
    match Manifest::load(dir) {
        Ok(m) => match m.parsed_dependencies() {
            Ok(deps) => vec![Check::ok(
                "ob.toml",
                format!(
                    "valid, {} dependenc{}",
                    deps.len(),
                    if deps.len() == 1 { "y" } else { "ies" }
                ),
            )],
            Err(e) => vec![Check::fail("ob.toml", format!("invalid dependency: {e}"))],
        },
        Err(e) => vec![Check::fail(
            "ob.toml",
            format!("{e} (is this an Orbita project?)"),
        )],
    }
}

/// The version the project pins against the one that runs.
fn check_orbita_version(dir: &Path) -> Vec<Check> {
    use crate::toolchain;
    let running = toolchain::running_version();
    match toolchain::project_requirement(dir) {
        Err(e) => vec![Check::fail("orbita", format!("{e}"))],
        Ok(None) => vec![Check::ok(
            "orbita",
            format!("no version pinned; add [project] orbita = \"^{running}\" to ob.toml"),
        )],
        Ok(Some(req)) if req.matches(&running) => {
            let mut checks = vec![Check::ok("orbita", format!("ob {running} satisfies {req}"))];
            match toolchain::locked_version(dir) {
                Ok(Some(locked)) if locked != running => checks.push(Check::warn(
                    "orbita lock",
                    format!(
                        "ob.lock records Orbita {locked} but this is {running}; run `ob self lock` to record this one, or `ob install {locked}` to get the locked one"
                    ),
                )),
                Ok(Some(locked)) => {
                    checks.push(Check::ok("orbita lock", format!("ob.lock records {locked}")));
                }
                Ok(None) => {}
                Err(e) => checks.push(Check::fail("orbita lock", format!("{e}"))),
            }
            checks
        }
        Ok(Some(req)) => vec![Check::fail(
            "orbita",
            toolchain::missing_message(&req, &running),
        )],
    }
}

/// Parses each config file directly: the runtime silently ignores a broken one.
fn check_config_files(dir: &Path) -> Vec<Check> {
    let mut found = Vec::new();
    let mut bad = Vec::new();
    let mut names = vec!["config.toml".to_string(), "config.local.toml".to_string()];
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if n.starts_with("config.") && n.ends_with(".toml") && !names.contains(&n) {
                names.push(n);
            }
        }
    }
    for n in names {
        let p = dir.join(&n);
        if !p.is_file() {
            continue;
        }
        found.push(n.clone());
        match std::fs::read_to_string(&p) {
            Ok(raw) => {
                if let Err(e) = toml::from_str::<toml::Value>(&raw) {
                    bad.push(format!("{n}: {}", e.message()));
                }
            }
            Err(e) => bad.push(format!("{n}: {e}")),
        }
    }
    if !bad.is_empty() {
        return vec![Check::fail("config", bad.join("; "))];
    }
    if found.is_empty() {
        return vec![Check::warn(
            "config",
            "no config.toml; built-in defaults are in use",
        )];
    }
    vec![Check::ok(
        "config",
        format!("{} parse(s) cleanly", found.join(", ")),
    )]
}

/// Unknown keys in built-in sections and wrongly typed values: `ob run` refuses these.
fn check_config_schema(dir: &Path) -> Vec<Check> {
    let report = crate::config_check::validate(dir);
    let mut out = Vec::new();
    // Syntax errors are already reported by `check_config_files`.
    let errors: Vec<&String> = report
        .errors
        .iter()
        .filter(|e| !e.contains("invalid TOML"))
        .collect();
    if !errors.is_empty() {
        let joined: Vec<&str> = errors.iter().map(|e| e.as_str()).collect();
        out.push(Check::fail("config schema", joined.join("; ")));
    }
    for w in report.warnings {
        out.push(Check::warn("config schema", w));
    }
    if out.is_empty() {
        out.push(Check::ok(
            "config schema",
            "no unknown keys, types are valid",
        ));
    }
    out
}

fn check_entry_point(dir: &Path) -> Vec<Check> {
    const ENTRIES: &[&str] = &[
        "src/main.tyl",
        "src/main.lua",
        "src/server.tyl",
        "src/server.lua",
    ];
    match ENTRIES.iter().find(|e| dir.join(e).is_file()) {
        Some(e) => vec![Check::ok("entry point", *e)],
        None => vec![Check::warn(
            "entry point",
            "none of src/main.tyl, src/main.lua, src/server.tyl found (scripts in ob.toml may still run)",
        )],
    }
}

/// Does any source file of the project load `ob:auth`? Only then is a signing secret required.
fn project_uses_auth(dir: &Path) -> bool {
    fn walk(dir: &Path, depth: usize) -> bool {
        if depth > 8 {
            return false;
        }
        let Ok(rd) = std::fs::read_dir(dir) else {
            return false;
        };
        for entry in rd.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if path.is_dir() {
                let skip = name.starts_with('.')
                    || matches!(
                        name.as_str(),
                        "target" | "dist" | "node_modules" | "storage"
                    );
                if !skip && walk(&path, depth + 1) {
                    return true;
                }
            } else if matches!(
                path.extension().and_then(|e| e.to_str()),
                Some("tyl" | "lua" | "luax" | "html")
            ) && std::fs::read_to_string(&path).is_ok_and(|s| s.contains("ob:auth"))
            {
                return true;
            }
        }
        false
    }
    walk(dir, 0)
}

/// Things that are fine in development and dangerous in production.
fn check_production(cfg: &AppConfig, uses_auth: bool) -> Vec<Check> {
    if !cfg.is_prod() {
        return vec![Check::ok(
            "production",
            "not in production mode; production checks skipped",
        )];
    }
    let mut out = Vec::new();
    if !uses_auth {
        out.push(Check::ok(
            "production secret",
            "not applicable: no source loads ob:auth",
        ));
    } else if cfg.app.secret.trim().len() < 32 {
        out.push(Check::fail(
            "production secret",
            "APP_SECRET is missing or shorter than 32 characters; ob:auth refuses to load without it (generate one with `openssl rand -hex 32`)",
        ));
    } else {
        out.push(Check::ok("production secret", "APP_SECRET is set"));
    }
    if !cfg.app.url.starts_with("https://") {
        out.push(Check::warn(
            "production url",
            format!(
                "APP_URL is '{}'; production should be served over https",
                cfg.app.url
            ),
        ));
    }
    if cfg.mail.driver == "log" {
        out.push(Check::warn(
            "production mail",
            "mail driver is 'log': emails are written to the log, not sent",
        ));
    }
    if matches!(backend(&cfg.database.path), Backend::Sqlite) {
        out.push(Check::warn(
            "production database",
            "SQLite in production is fine for a single node only; use PostgreSQL or MySQL to scale out",
        ));
    }
    out
}

#[derive(Debug, PartialEq, Eq)]
pub enum Backend {
    Sqlite,
    Postgres,
    Mysql,
}

pub fn backend(url_or_path: &str) -> Backend {
    let lower = url_or_path.to_ascii_lowercase();
    if lower.starts_with("postgres://") || lower.starts_with("postgresql://") {
        Backend::Postgres
    } else if lower.starts_with("mysql://") {
        Backend::Mysql
    } else {
        Backend::Sqlite
    }
}

/// `scheme://[user[:pass]@]host[:port][/...]` -> `(host, port)`. The credentials are dropped, so
/// they can never end up in the report.
pub fn host_port(url: &str, default_port: u16) -> Option<(String, u16)> {
    let rest = url.split_once("://")?.1;
    let authority = rest.split(['/', '?', '#']).next()?;
    let hostport = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    if hostport.is_empty() || hostport.starts_with('[') {
        return None;
    }
    match hostport.rsplit_once(':') {
        Some((h, p)) if !h.is_empty() => Some((h.to_string(), p.parse().ok()?)),
        _ => Some((hostport.to_string(), default_port)),
    }
}

fn tcp_reachable(host: &str, port: u16) -> Result<(), String> {
    let addr = (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("cannot resolve {host}: {e}"))?
        .next()
        .ok_or_else(|| format!("no address for {host}"))?;
    TcpStream::connect_timeout(&addr, Duration::from_secs(2))
        .map(|_| ())
        .map_err(|e| format!("cannot connect to {host}:{port}: {e}"))
}

/// Returns whether the database can be used for the migration check.
fn check_database(dir: &Path, cfg: &AppConfig, out: &mut Vec<Check>) -> bool {
    let target = &cfg.database.path;
    match backend(target) {
        Backend::Sqlite => {
            if target == ":memory:" || target.is_empty() {
                out.push(Check::ok("database", "SQLite in memory"));
                return false;
            }
            let path = resolve(dir, target.trim_start_matches("sqlite://"));
            match path.parent() {
                Some(parent) if parent.as_os_str().is_empty() || parent.is_dir() => {
                    let state = if path.is_file() {
                        "exists"
                    } else {
                        "will be created on first use"
                    };
                    out.push(Check::ok(
                        "database",
                        format!("SQLite {} ({state})", path.display()),
                    ));
                    path.is_file()
                }
                Some(parent) => {
                    // The runtime creates the directory on first use.
                    out.push(Check::ok(
                        "database",
                        format!(
                            "SQLite {} (directory {} will be created on first use)",
                            path.display(),
                            parent.display()
                        ),
                    ));
                    false
                }
                None => false,
            }
        }
        b => {
            let (label, default_port) = if b == Backend::Postgres {
                ("PostgreSQL", 5432)
            } else {
                ("MySQL", 3306)
            };
            let Some((host, port)) = host_port(target, default_port) else {
                out.push(Check::fail(
                    "database",
                    format!("cannot read host and port from the {label} URL"),
                ));
                return false;
            };
            match tcp_reachable(&host, port) {
                Ok(()) => {
                    out.push(Check::ok(
                        "database",
                        format!("{label} reachable at {host}:{port}"),
                    ));
                    true
                }
                Err(e) => {
                    out.push(Check::fail("database", format!("{label}: {e}")));
                    false
                }
            }
        }
    }
}

/// Optional services: only checked when the project actually configures them.
fn check_services(dir: &Path, cfg: &AppConfig, out: &mut Vec<Check>) {
    if cfg.cache.driver == "redis" {
        match host_port(&cfg.cache.url, 6379) {
            Some((h, p)) => out.push(match tcp_reachable(&h, p) {
                Ok(()) => Check::ok("cache", format!("Redis reachable at {h}:{p}")),
                Err(e) => Check::fail("cache", format!("Redis: {e}")),
            }),
            None => out.push(Check::fail(
                "cache",
                "cannot read host and port from the Redis URL",
            )),
        }
    }
    check_queue(cfg, out);
    let merged = AppConfig::load_merged_toml(dir);
    let mongo_configured = merged.get("mongo").is_some()
        || std::env::var("MONGODB_URL").is_ok()
        || std::env::var("ORBITA_MONGO").is_ok();
    if mongo_configured {
        match host_port(&cfg.mongo.url, 27017) {
            Some((h, p)) => out.push(match tcp_reachable(&h, p) {
                Ok(()) => Check::ok("mongodb", format!("reachable at {h}:{p}")),
                Err(e) => Check::fail("mongodb", e),
            }),
            // `mongodb+srv://` resolves through DNS SRV records; nothing to probe here.
            None => out.push(Check::ok(
                "mongodb",
                "configured (SRV or unusual URL; not probed)",
            )),
        }
    }
}

/// `[queue]`: the `database` driver needs nothing here (the database check covers it); the others
/// are probed with a TCP connection (the broker's host and port) or checked for what they cannot run without.
fn check_queue(cfg: &AppConfig, out: &mut Vec<Check>) {
    let q = &cfg.queue;
    let probe = |name: &'static str, label: &str, url: &str, port: u16, out: &mut Vec<Check>| {
        out.push(match host_port(url, port) {
            Some((h, p)) => match tcp_reachable(&h, p) {
                Ok(()) => Check::ok(name, format!("{label} reachable at {h}:{p}")),
                Err(e) => Check::fail(name, format!("{label}: {e}")),
            },
            None => Check::fail(
                name,
                format!("cannot read host and port from the {label} URL"),
            ),
        });
    };
    match q.driver.as_str() {
        "redis" => {
            let url = [q.redis_url.as_str(), cfg.cache.url.as_str(), "redis://127.0.0.1/"]
                .into_iter()
                .find(|u| !u.is_empty())
                .unwrap_or_default();
            probe("queue", "Redis (queue)", url, 6379, out);
        }
        "rabbitmq" => probe("queue", "RabbitMQ", &q.amqp_url, 5672, out),
        "sqs" => {
            if !q.sqs_endpoint.is_empty() {
                probe("queue", "SQS endpoint", &q.sqs_endpoint, 80, out);
            }
            let has = |k: &str| std::env::var(k).is_ok_and(|v| !v.is_empty());
            if q.sqs_endpoint.is_empty() && !(has("AWS_ACCESS_KEY_ID") && has("AWS_SECRET_ACCESS_KEY")) {
                out.push(Check::fail(
                    "queue",
                    "the sqs driver needs AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY in the environment",
                ));
            }
        }
        "database" | "sync" | "" => {}
        other if q.driver_module.is_empty() => out.push(Check::fail(
            "queue",
            format!("[queue] driver \"{other}\" is not built in; set [queue] driver_module to the module that registers it"),
        )),
        _ => {}
    }
    if matches!(q.driver.as_str(), "sqs" | "rabbitmq") && q.store.is_empty() {
        out.push(Check::warn(
            "queue",
            "no [queue] store: unique_key, without_overlapping and rate_limit will be refused (set it to \"database\" or \"redis\")",
        ));
    }
}

fn check_migrations(dir: &Path) -> Vec<Check> {
    if !crate::migrations::migrations_dir(dir).is_dir() {
        return vec![Check::ok("migrations", "no migrations/ directory")];
    }
    match crate::migrations::migration_status(dir) {
        Ok(list) => {
            let pending: Vec<_> = list
                .iter()
                .filter(|m| !m.applied)
                .map(|m| m.name.as_str())
                .collect();
            if pending.is_empty() {
                vec![Check::ok(
                    "migrations",
                    format!("{} applied, none pending", list.len()),
                )]
            } else {
                vec![Check::warn(
                    "migrations",
                    format!(
                        "{} pending ({}); run `ob db migrate`",
                        pending.len(),
                        pending.join(", ")
                    ),
                )]
            }
        }
        Err(e) => vec![Check::warn(
            "migrations",
            format!("could not read migration status: {e}"),
        )],
    }
}

/// A seed whose file changed after it ran is worth a line; nothing else about seeds is a problem.
fn check_seeds(dir: &Path) -> Vec<Check> {
    match crate::migrations::seed_status(dir) {
        Ok(list) => {
            let changed: Vec<&str> = list
                .iter()
                .filter(|s| s.state == crate::migrations::SeedState::Changed)
                .map(|s| s.name.as_str())
                .collect();
            if changed.is_empty() {
                Vec::new()
            } else {
                vec![Check::warn(
                    "seeds",
                    format!(
                        "{} changed since they ran ({}); `ob db seed --only <name> --force` runs one again",
                        changed.len(),
                        changed.join(", ")
                    ),
                )]
            }
        }
        Err(_) => Vec::new(),
    }
}

/// `ob.toml` against `ob.lock` and `.ob/packages/`.
fn check_lockfile(dir: &Path) -> Vec<Check> {
    let Ok(manifest) = Manifest::load(dir) else {
        return Vec::new();
    };
    let Ok(deps) = manifest.parsed_dependencies() else {
        return Vec::new();
    };
    let lock = match Lockfile::load_or_default(dir) {
        Ok(l) => l,
        Err(e) => return vec![Check::fail("ob.lock", e.to_string())],
    };
    let mut problems = Vec::new();
    for (alias, spec) in &deps {
        match lock.get(alias) {
            None => problems.push(format!("'{alias}' is not locked")),
            Some(entry) if !entry.matches_spec(&spec.source(), &spec.reference) => {
                problems.push(format!("'{alias}' in ob.lock differs from ob.toml"));
            }
            Some(_) => {
                if !dir.join(".ob/packages").join(alias).is_dir() {
                    problems.push(format!("'{alias}' is locked but not installed"));
                }
            }
        }
    }
    for p in &lock.package {
        if !deps.iter().any(|(a, _)| a == &p.name) {
            problems.push(format!("'{}' is locked but no longer in ob.toml", p.name));
        }
    }
    if problems.is_empty() {
        vec![Check::ok(
            "dependencies",
            format!("{} in sync with ob.lock", deps.len()),
        )]
    } else {
        vec![Check::warn(
            "dependencies",
            format!("{}; run `ob sync`", problems.join("; ")),
        )]
    }
}

fn check_port(cfg: &AppConfig) -> Check {
    let (host, port) = (cfg.server.host.as_str(), cfg.server.port);
    match TcpListener::bind((host, port)) {
        Ok(_) => Check::ok("port", format!("{host}:{port} is free")),
        Err(e) => Check::warn(
            "port",
            format!("{host}:{port} cannot be bound ({e}); is the app already running?"),
        ),
    }
}

/// Local secrets must not be committed.
fn check_gitignore(dir: &Path) -> Vec<Check> {
    if !dir.join(".git").exists() && !dir.join(".gitignore").is_file() {
        return Vec::new();
    }
    let ignore = std::fs::read_to_string(dir.join(".gitignore")).unwrap_or_default();
    let ignored = |name: &str| {
        ignore.lines().map(str::trim).any(|l| {
            l == name
                || l == format!("/{name}")
                || (l.ends_with('*') && name.starts_with(l.trim_end_matches('*')) && !l.is_empty())
        })
    };
    let mut leaks = Vec::new();
    for secret in [".env", "config.local.toml", "storage/.app_secret"] {
        if dir.join(secret).exists() && !ignored(secret) {
            leaks.push(secret);
        }
    }
    let tracked = tracked_secrets(dir);
    if !tracked.is_empty() {
        // Ignoring a file does not untrack it: what is already committed stays in the history.
        vec![Check::warn(
            "secrets",
            format!(
                "{} tracked by git: `git rm --cached` it and rotate what it holds (the history keeps it)",
                tracked.join(", ")
            ),
        )]
    } else if leaks.is_empty() {
        vec![Check::ok(
            "secrets",
            "local secret files are git-ignored (or absent)",
        )]
    } else {
        vec![Check::warn(
            "secrets",
            format!("{} exist(s) but are not in .gitignore", leaks.join(", ")),
        )]
    }
}

/// The local secret files that git already tracks (asked of `git`; none when it is absent or this is no repository).
fn tracked_secrets(dir: &Path) -> Vec<&'static str> {
    const SECRETS: [&str; 3] = [".env", "config.local.toml", "storage/.app_secret"];
    if !dir.join(".git").exists() {
        return Vec::new();
    }
    let Ok(out) = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["ls-files", "--"])
        .args(SECRETS)
        .output()
    else {
        return Vec::new();
    };
    let listed = String::from_utf8_lossy(&out.stdout);
    SECRETS
        .into_iter()
        .filter(|s| listed.lines().any(|l| l.trim() == *s))
        .collect()
}

/// A project that talks to agents (`AGENTS.md` or `.agents/`) and keeps a secret file should tell the
/// agent to leave it alone: some ignore file must name it.
fn check_agent_ignore(dir: &Path) -> Vec<Check> {
    if !dir.join("AGENTS.md").is_file() && !dir.join(".agents").is_dir() {
        return Vec::new();
    }
    let present: Vec<&str> = [".env", "config.local.toml"]
        .into_iter()
        .filter(|f| dir.join(f).exists())
        .collect();
    if present.is_empty() {
        return Vec::new();
    }
    let covered = |file: &str| {
        [
            ".geminiignore",
            ".aiderignore",
            ".cursorignore",
            ".codeiumignore",
        ]
        .iter()
        .filter_map(|i| std::fs::read_to_string(dir.join(i)).ok())
        .any(|t| {
            t.lines()
                .map(str::trim)
                .any(|l| l == file || l == format!("{file}.*") || l == ".env.*")
        })
    };
    let open: Vec<&str> = present.into_iter().filter(|f| !covered(f)).collect();
    if open.is_empty() {
        vec![Check::ok(
            "agent ignore",
            "secret files are named in an agent ignore file",
        )]
    } else {
        vec![Check::warn(
            "agent ignore",
            format!(
                "{} can be read by an agent: run `ob agent ignore`",
                open.join(", ")
            ),
        )]
    }
}

fn resolve(dir: &Path, p: &str) -> PathBuf {
    let path = Path::new(p);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        dir.join(path)
    }
}

#[cfg(test)]
mod tests;
