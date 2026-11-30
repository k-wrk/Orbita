use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rusqlite::Connection;

use crate::config::AppConfig;

#[derive(Debug, Clone)]
pub struct MigrationStatus {
    pub name: String,
    pub applied: bool,
}

pub fn migrations_dir(project_dir: &Path) -> PathBuf {
    project_dir.join("migrations")
}

/// Gera uma nova migration sequencial em `migrations/001_<name>.sql`
pub fn generate_migration(project_dir: &Path, raw_name: &str) -> Result<PathBuf> {
    let clean: String = raw_name
        .trim()
        .to_ascii_lowercase()
        .replace(['-', ' '], "_");
    if clean.is_empty() || !clean.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        anyhow::bail!("invalid migration name '{raw_name}': use letters, numbers, '_' or '-'");
    }

    let dir = migrations_dir(project_dir);
    fs::create_dir_all(&dir)?;

    let existing = list_migration_files(&dir)?;
    let next_num = existing.len() + 1;
    let filename = format!("{next_num:03}_{clean}.sql");
    let path = dir.join(&filename);

    let template = format!(
        "-- Migration: {filename}\n-- Write your SQL DDL/DML statements below.\n\n-- Example:\n-- ALTER TABLE tasks ADD COLUMN due_date TEXT;\n"
    );
    fs::write(&path, template)
        .with_context(|| format!("failed to write migration '{}'", path.display()))?;

    Ok(path)
}

/// Executa todas as migrations pendentes em `migrations/*.sql` dentro de transação.
pub fn run_migrations(project_dir: &Path) -> Result<Vec<String>> {
    let conn = open_project_db(project_dir)?;
    ensure_migrations_table(&conn)?;

    let applied = load_applied_set(&conn)?;
    let files = list_migration_files(&migrations_dir(project_dir))?;
    let mut newly_applied = Vec::new();

    for (name, path) in files {
        if applied.contains(&name) {
            continue;
        }
        let sql = fs::read_to_string(&path)
            .with_context(|| format!("failed to read migration '{}'", path.display()))?;

        conn.execute_batch("BEGIN TRANSACTION;")?;
        match conn.execute_batch(&sql) {
            Ok(()) => {
                conn.execute(
                    "INSERT INTO _orbita_migrations (name) VALUES (?1)",
                    rusqlite::params![&name],
                )?;
                conn.execute_batch("COMMIT;")?;
                newly_applied.push(name);
            }
            Err(e) => {
                let _ = conn.execute_batch("ROLLBACK;");
                anyhow::bail!("migration '{name}' failed: {e}");
            }
        }
    }

    Ok(newly_applied)
}

/// Retorna o status de todas as migrations (`applied` vs `pending`).
pub fn migration_status(project_dir: &Path) -> Result<Vec<MigrationStatus>> {
    let conn = open_project_db(project_dir)?;
    ensure_migrations_table(&conn)?;

    let applied = load_applied_set(&conn)?;
    let files = list_migration_files(&migrations_dir(project_dir))?;

    Ok(files
        .into_iter()
        .map(|(name, _)| MigrationStatus {
            applied: applied.contains(&name),
            name,
        })
        .collect())
}

fn open_project_db(project_dir: &Path) -> Result<Connection> {
    let cfg = AppConfig::load(project_dir);
    let target = cfg.database.path;
    if target == ":memory:" {
        return Connection::open_in_memory().context("failed to open in-memory sqlite");
    }
    let db_path = if Path::new(&target).is_absolute() {
        PathBuf::from(&target)
    } else {
        project_dir.join(&target)
    };
    if let Some(parent) = db_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    Connection::open(&db_path)
        .with_context(|| format!("failed to open sqlite database '{}'", db_path.display()))
}

fn ensure_migrations_table(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS _orbita_migrations (
            name TEXT PRIMARY KEY,
            applied_at TEXT NOT NULL DEFAULT (datetime('now'))
        );",
    )?;
    Ok(())
}

fn load_applied_set(conn: &Connection) -> Result<HashSet<String>> {
    let mut stmt = conn.prepare("SELECT name FROM _orbita_migrations")?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
    let mut set = HashSet::new();
    for r in rows {
        set.insert(r?);
    }
    Ok(set)
}

fn list_migration_files(dir: &Path) -> Result<Vec<(String, PathBuf)>> {
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_file()
            && let Some(name) = path.file_name().and_then(|n| n.to_str())
            && name.ends_with(".sql")
        {
            files.push((name.to_string(), path));
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_runs_and_tracks_migrations() {
        let tmp = std::env::temp_dir().join(format!("orbita_mig_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        fs::write(
            tmp.join("config.toml"),
            "[database]\npath = \"storage/test.db\"\n",
        )
        .unwrap();

        let m1 = generate_migration(&tmp, "create_items").unwrap();
        assert!(m1.ends_with("001_create_items.sql"));
        fs::write(&m1, "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT);").unwrap();

        let status_before = migration_status(&tmp).unwrap();
        assert_eq!(status_before.len(), 1);
        assert!(!status_before[0].applied);

        let ran = run_migrations(&tmp).unwrap();
        assert_eq!(ran, vec!["001_create_items.sql"]);

        // Running again is idempotent
        let ran_again = run_migrations(&tmp).unwrap();
        assert!(ran_again.is_empty());

        let status_after = migration_status(&tmp).unwrap();
        assert!(status_after[0].applied);

        let _ = fs::remove_dir_all(&tmp);
    }
}
