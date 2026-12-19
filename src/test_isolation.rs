//! Keeps `ob test` away from the development database.
//!
//! There is no special mechanism: `ob test` runs with `APP_ENV=test`, so the project's
//! `config.test.toml` applies like any other environment profile, and a project that has none gets a
//! warning that says what to add. `--reset`, which drops every table, only accepts a database whose
//! name says it is for tests.

use std::path::Path;

use crate::config::{AppConfig, redact_database_url};

/// Profile `ob test` runs under when `APP_ENV` is not set.
pub const TEST_PROFILE: &str = "test";

/// The name a database is known by: the last path segment of a URL, or a file path.
fn database_name(target: &str) -> String {
    let no_query = target.split('?').next().unwrap_or(target);
    if no_query.contains("://") {
        no_query
            .rsplit('/')
            .next()
            .filter(|n| !n.contains(':') && !n.contains('@'))
            .unwrap_or("")
            .to_string()
    } else {
        no_query.to_string()
    }
}

/// Does the database name say it is for tests (`app_test`, `test.db`, `:memory:`)?
pub fn looks_like_a_test_database(target: &str) -> bool {
    target == ":memory:" || database_name(target).to_lowercase().contains("test")
}

/// `--reset` drops every table, so it only runs against something that is plainly a test database.
pub fn check_reset_target(target: &str) -> anyhow::Result<()> {
    if looks_like_a_test_database(target) {
        return Ok(());
    }
    anyhow::bail!(
        "--reset drops every table, and '{}' does not look like a test database. \
         Use a database whose name contains 'test' (for example `orbita_test`).",
        redact_database_url(target)
    )
}

fn project_uses_a_database(dir: &Path) -> bool {
    let has_migrations = std::fs::read_dir(dir.join("migrations"))
        .map(|rd| {
            rd.flatten()
                .any(|e| e.path().extension().is_some_and(|x| x == "sql"))
        })
        .unwrap_or(false);
    has_migrations
        || std::fs::read_to_string(dir.join("config.toml"))
            .is_ok_and(|c| c.contains("[database]") || c.contains("[mongo]"))
}

/// Warnings for a test run that would write to a real database. Empty when the run is isolated:
/// `--database` was given, `config.test.toml` exists, or the project has no database.
pub fn isolation_warnings(dir: &Path, database_flag: bool) -> Vec<String> {
    let mut shadowed = shadowed_by_environment(dir, |k| std::env::var(k).ok());
    shadowed.extend(isolation_warnings_for_config(dir, database_flag));
    shadowed
}

/// Environment variables win over `config.test.toml`: an exported `DATABASE_URL` makes `ob test` use the
/// development database without a word, and a test that passed on one machine fails on another.
fn shadowed_by_environment(dir: &Path, env: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let Ok(test_cfg) = std::fs::read_to_string(dir.join("config.test.toml")) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (var, section) in [("DATABASE_URL", "[database]"), ("CACHE_DRIVER", "[cache]")] {
        if env(var).is_some_and(|v| !v.trim().is_empty()) && test_cfg.contains(section) {
            out.push(format!(
                "{var} is set in your environment and overrides the {section} section of config.test.toml: the tests will not use the test configuration. Unset it (`unset {var}`) to run them in isolation."
            ));
        }
    }
    out
}

fn isolation_warnings_for_config(dir: &Path, database_flag: bool) -> Vec<String> {
    if database_flag || dir.join("config.test.toml").is_file() || !project_uses_a_database(dir) {
        return Vec::new();
    }
    let cfg = AppConfig::load(dir);
    let mut out = Vec::new();
    if cfg.database.path != ":memory:" {
        out.push(format!(
            "tests will use the database '{}'. Add a config.test.toml with `[database] url = \":memory:\"` \
             (see the Testing guide) so `ob test` leaves your development data alone.",
            redact_database_url(&cfg.database.path)
        ));
    }
    let mongo_in_config =
        std::fs::read_to_string(dir.join("config.toml")).is_ok_and(|c| c.contains("[mongo]"));
    if mongo_in_config && !looks_like_a_test_database(&cfg.mongo.url) {
        out.push(format!(
            "tests will use the MongoDB database '{}'. Add a config.test.toml with a `[mongo] url` that ends in `_test`.",
            database_name(&cfg.mongo.url)
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_exported_variable_that_shadows_the_test_config_is_reported() {
        let dir = std::env::temp_dir().join(format!("ob-shadow-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("config.test.toml"),
            "[database]\nurl = \":memory:\"\n",
        )
        .unwrap();
        let env = |k: &str| (k == "DATABASE_URL" || k == "CACHE_DRIVER").then(|| "x".to_string());
        let w = shadowed_by_environment(&dir, env);
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].contains("DATABASE_URL") && w[0].contains("unset"));
        assert!(shadowed_by_environment(&dir, |_| None).is_empty());
    }

    #[test]
    fn names_are_read_from_urls_and_paths() {
        assert_eq!(
            database_name("postgres://u:p@host:5432/app_test?ssl=1"),
            "app_test"
        );
        assert_eq!(database_name("mongodb://127.0.0.1:27017/orbita"), "orbita");
        assert_eq!(database_name("storage/app.db"), "storage/app.db");
        // No database in the URL: not mistaken for the host.
        assert_eq!(database_name("mysql://u@host:3306"), "");
    }

    #[test]
    fn reset_only_accepts_test_databases() {
        for ok in [
            ":memory:",
            "postgres://u:p@h/orbita_test",
            "mysql://u@h:3306/App_TEST",
            "storage/test.db",
        ] {
            assert!(check_reset_target(ok).is_ok(), "{ok}");
        }
        for bad in [
            "storage/app.db",
            "postgres://u:p@h/orbita",
            "mysql://u@h/production",
            "postgres://testuser:p@h/orbita",
        ] {
            let err = check_reset_target(bad).unwrap_err().to_string();
            assert!(
                err.contains("does not look like a test database"),
                "{bad}: {err}"
            );
            assert!(!err.contains(":p@"), "password leaked: {err}");
        }
    }
}
