use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
#[cfg(feature = "mysql")]
use mysql::prelude::Queryable;
use rusqlite::Connection;

use crate::config::AppConfig;
use crate::runtime::db::DbDialect;

#[derive(Debug, Clone)]
pub struct MigrationStatus {
    pub name: String,
    pub applied: bool,
}

pub fn migrations_dir(project_dir: &Path) -> PathBuf {
    project_dir.join("migrations")
}

/// Splits a migration file into `(up_sql, down_sql)` using optional
/// `-- +migrate Up` and `-- +migrate Down` markers.
/// If no markers are present, the entire file is treated as `up_sql`.
pub fn split_up_down_sql(raw: &str) -> (String, Option<String>) {
    let mut up = Vec::new();
    let mut down = Vec::new();
    let mut in_down = false;
    let mut saw_down = false;

    for line in raw.lines() {
        let lower = line.trim().to_ascii_lowercase();
        if lower == "-- +migrate down" || lower == "-- down" {
            in_down = true;
            saw_down = true;
            continue;
        }
        if lower == "-- +migrate up" || lower == "-- up" {
            in_down = false;
            continue;
        }
        if in_down {
            down.push(line);
        } else {
            up.push(line);
        }
    }

    let up_sql = up.join("\n").trim().to_string();
    let down_sql = if saw_down {
        let d = down.join("\n").trim().to_string();
        if d.is_empty() { None } else { Some(d) }
    } else {
        None
    };
    (up_sql, down_sql)
}

/// Generates a new sequential migration in `migrations/001_<name>.sql`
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
        "-- Migration: {filename}\n-- +migrate Up\n-- Write your SQL DDL/DML statements below.\n\n-- Example:\n-- ALTER TABLE tasks ADD COLUMN due_date TEXT;\n\n-- +migrate Down\n-- Write rollback SQL statements below (used by `ob db rollback`).\n"
    );
    fs::write(&path, template)
        .with_context(|| format!("failed to write migration '{}'", path.display()))?;

    Ok(path)
}

/// Like [`generate_migration`], with the Up and Down SQL already filled in.
pub fn generate_migration_with_sql(
    project_dir: &Path,
    raw_name: &str,
    up_sql: &str,
    down_sql: &str,
) -> Result<PathBuf> {
    let path = generate_migration(project_dir, raw_name)?;
    let filename = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    let body = format!(
        "-- Migration: {filename}\n-- +migrate Up\n{}\n\n-- +migrate Down\n{}\n",
        up_sql.trim_end_matches('\n'),
        down_sql.trim_end_matches('\n')
    );
    fs::write(&path, body)
        .with_context(|| format!("failed to write migration '{}'", path.display()))?;
    Ok(path)
}

mod safety;
mod seeds;
pub use safety::{backup_sqlite, describe_target, migration_plan, next_migration_name};
pub use seeds::{SeedFile, SeedSession, SeedState, SeedStatus, seed_files, seed_status};

enum MigrationDb {
    Sqlite(Connection),
    #[cfg(feature = "postgres")]
    Postgres(postgres::Client),
    #[cfg(feature = "mysql")]
    Mysql(mysql::PooledConn),
}

impl MigrationDb {
    /// Takes the cross-instance migration lock (see `migration_lock`). For SQLite the lock is the
    /// returned file, held for as long as it lives; PostgreSQL and MySQL tie it to this session.
    fn acquire_lock(&mut self, project_dir: &Path) -> Result<Option<fs::File>> {
        use crate::migration_lock as lock;
        let timeout = lock::timeout();
        match self {
            #[cfg(feature = "postgres")]
            Self::Postgres(client) => {
                lock::wait_for(timeout, || {
                    let row = client
                        .query_one("SELECT pg_try_advisory_lock($1)", &[&lock::PG_LOCK_KEY])?;
                    Ok(row.get::<_, bool>(0))
                })?;
                Ok(None)
            }
            #[cfg(feature = "mysql")]
            Self::Mysql(conn) => {
                lock::wait_for(timeout, || {
                    let got: Option<Option<i64>> =
                        conn.exec_first("SELECT GET_LOCK(?, 0)", (lock::MYSQL_LOCK_NAME,))?;
                    Ok(got.flatten() == Some(1))
                })?;
                Ok(None)
            }
            Self::Sqlite(_) => {
                let target = AppConfig::load(project_dir).database.path;
                if target == ":memory:" {
                    return Ok(None);
                }
                let path = if Path::new(&target).is_absolute() {
                    PathBuf::from(&target)
                } else {
                    project_dir.join(&target)
                };
                Ok(Some(lock::lock_file(&path, timeout)?))
            }
        }
    }

    /// Gives the PostgreSQL or MySQL lock back at once instead of waiting for the connection to
    /// close. Best effort: the server releases it with the session anyway.
    fn release_lock(&mut self) {
        match self {
            #[cfg(feature = "postgres")]
            Self::Postgres(client) => {
                let _ = client.execute(
                    "SELECT pg_advisory_unlock($1)",
                    &[&crate::migration_lock::PG_LOCK_KEY],
                );
            }
            #[cfg(feature = "mysql")]
            Self::Mysql(conn) => {
                let _ = conn.exec_drop(
                    "SELECT RELEASE_LOCK(?)",
                    (crate::migration_lock::MYSQL_LOCK_NAME,),
                );
            }
            Self::Sqlite(_) => {}
        }
    }

    fn open(project_dir: &Path) -> Result<Self> {
        let cfg = AppConfig::load(project_dir);
        let target = cfg.database.path;
        match DbDialect::from_target(&target) {
            #[cfg(feature = "postgres")]
            DbDialect::Postgres => {
                let client = postgres::Client::connect(&target, postgres::NoTls)
                    .with_context(|| format!("failed to connect to postgres '{target}'"))?;
                Ok(Self::Postgres(client))
            }
            #[cfg(not(feature = "postgres"))]
            DbDialect::Postgres => {
                anyhow::bail!(
                    "PostgreSQL migrations are not enabled in this build (rebuild with --features postgres)"
                )
            }
            #[cfg(feature = "mysql")]
            DbDialect::Mysql => {
                let pool = mysql::Pool::new(target.as_str())
                    .with_context(|| format!("failed to connect to mysql '{target}'"))?;
                let conn = pool.get_conn().context("failed to acquire mysql conn")?;
                Ok(Self::Mysql(conn))
            }
            #[cfg(not(feature = "mysql"))]
            DbDialect::Mysql => {
                anyhow::bail!(
                    "MySQL migrations are not enabled in this build (rebuild with --features mysql)"
                )
            }
            DbDialect::Sqlite => {
                if target == ":memory:" {
                    let c =
                        Connection::open_in_memory().context("failed to open in-memory sqlite")?;
                    return Ok(Self::Sqlite(c));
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
                let c = Connection::open(&db_path).with_context(|| {
                    format!("failed to open sqlite database '{}'", db_path.display())
                })?;
                Ok(Self::Sqlite(c))
            }
        }
    }

    /// Every table in the database with its column names, in column order.
    fn live_schema(&mut self) -> Result<BTreeMap<String, Vec<String>>> {
        let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
        match self {
            Self::Sqlite(conn) => {
                let mut stmt = conn.prepare(
                    "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
                )?;
                let tables: Vec<String> = stmt
                    .query_map([], |row| row.get::<_, String>(0))?
                    .collect::<std::result::Result<_, _>>()?;
                for table in tables {
                    let quoted = table.replace('"', "\"\"");
                    let mut info = conn.prepare(&format!("PRAGMA table_info(\"{quoted}\")"))?;
                    let cols: Vec<String> = info
                        .query_map([], |row| row.get::<_, String>(1))?
                        .collect::<std::result::Result<_, _>>()?;
                    out.insert(table, cols);
                }
            }
            #[cfg(feature = "postgres")]
            Self::Postgres(client) => {
                for row in client.query(
                    "SELECT table_name::text, column_name::text FROM information_schema.columns \
                     WHERE table_schema = current_schema() ORDER BY table_name, ordinal_position",
                    &[],
                )? {
                    out.entry(row.get::<_, String>(0))
                        .or_default()
                        .push(row.get::<_, String>(1));
                }
            }
            #[cfg(feature = "mysql")]
            Self::Mysql(conn) => {
                let rows: Vec<(String, String)> = conn.query(
                    "SELECT CAST(table_name AS CHAR), CAST(column_name AS CHAR) \
                     FROM information_schema.columns WHERE table_schema = DATABASE() \
                     ORDER BY table_name, ordinal_position",
                )?;
                for (t, c) in rows {
                    out.entry(t).or_default().push(c);
                }
            }
        }
        Ok(out)
    }

    fn drop_tables(&mut self, tables: &[String]) -> Result<()> {
        if tables.is_empty() {
            return Ok(());
        }
        match self {
            Self::Sqlite(conn) => {
                for t in tables {
                    conn.execute_batch(&format!(
                        "DROP TABLE IF EXISTS \"{}\";",
                        t.replace('"', "\"\"")
                    ))?;
                }
            }
            #[cfg(feature = "postgres")]
            Self::Postgres(client) => {
                for t in tables {
                    client.batch_execute(&format!(
                        "DROP TABLE IF EXISTS \"{}\" CASCADE;",
                        t.replace('"', "\"\"")
                    ))?;
                }
            }
            #[cfg(feature = "mysql")]
            Self::Mysql(conn) => {
                conn.query_drop("SET FOREIGN_KEY_CHECKS = 0")?;
                for t in tables {
                    conn.query_drop(format!("DROP TABLE IF EXISTS `{}`", t.replace('`', "``")))?;
                }
                conn.query_drop("SET FOREIGN_KEY_CHECKS = 1")?;
            }
        }
        Ok(())
    }

    fn ensure_table(&mut self) -> Result<()> {
        match self {
            Self::Sqlite(conn) => {
                conn.execute_batch(
                    "CREATE TABLE IF NOT EXISTS _orbita_migrations (
                        name TEXT PRIMARY KEY,
                        applied_at TEXT NOT NULL DEFAULT (datetime('now'))
                    );",
                )?;
            }
            #[cfg(feature = "postgres")]
            Self::Postgres(client) => {
                client.batch_execute(
                    "CREATE TABLE IF NOT EXISTS _orbita_migrations (
                        name TEXT PRIMARY KEY,
                        applied_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
                    );",
                )?;
            }
            #[cfg(feature = "mysql")]
            Self::Mysql(conn) => {
                conn.query_drop(
                    "CREATE TABLE IF NOT EXISTS _orbita_migrations (
                        name VARCHAR(255) PRIMARY KEY,
                        applied_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
                    );",
                )?;
            }
        }
        Ok(())
    }

    fn load_applied_ordered(&mut self) -> Result<Vec<String>> {
        let mut list = Vec::new();
        match self {
            Self::Sqlite(conn) => {
                let mut stmt =
                    conn.prepare("SELECT name FROM _orbita_migrations ORDER BY name ASC")?;
                let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
                for r in rows {
                    list.push(r?);
                }
            }
            #[cfg(feature = "postgres")]
            Self::Postgres(client) => {
                for row in
                    client.query("SELECT name FROM _orbita_migrations ORDER BY name ASC", &[])?
                {
                    list.push(row.get::<_, String>(0));
                }
            }
            #[cfg(feature = "mysql")]
            Self::Mysql(conn) => {
                let rows: Vec<String> =
                    conn.query("SELECT name FROM _orbita_migrations ORDER BY name ASC")?;
                list.extend(rows);
            }
        }
        Ok(list)
    }

    fn apply_one(&mut self, name: &str, up_sql: &str) -> Result<()> {
        match self {
            Self::Sqlite(conn) => {
                conn.execute_batch("BEGIN TRANSACTION;")?;
                match conn.execute_batch(up_sql) {
                    Ok(()) => {
                        conn.execute(
                            "INSERT INTO _orbita_migrations (name) VALUES (?1)",
                            rusqlite::params![name],
                        )?;
                        conn.execute_batch("COMMIT;")?;
                        Ok(())
                    }
                    Err(e) => {
                        let _ = conn.execute_batch("ROLLBACK;");
                        anyhow::bail!("migration '{name}' failed: {e}");
                    }
                }
            }
            #[cfg(feature = "postgres")]
            Self::Postgres(client) => {
                client.batch_execute("BEGIN;")?;
                match client.batch_execute(up_sql) {
                    Ok(()) => {
                        client.execute(
                            "INSERT INTO _orbita_migrations (name) VALUES ($1)",
                            &[&name],
                        )?;
                        client.batch_execute("COMMIT;")?;
                        Ok(())
                    }
                    Err(e) => {
                        let _ = client.batch_execute("ROLLBACK;");
                        anyhow::bail!(
                            "migration '{name}' failed: {}",
                            crate::runtime::db::pg_error_text(&e)
                        );
                    }
                }
            }
            #[cfg(feature = "mysql")]
            Self::Mysql(conn) => {
                conn.query_drop("START TRANSACTION;")?;
                match conn.query_drop(up_sql) {
                    Ok(()) => {
                        conn.exec_drop(
                            "INSERT INTO _orbita_migrations (name) VALUES (?)",
                            (name,),
                        )?;
                        conn.query_drop("COMMIT;")?;
                        Ok(())
                    }
                    Err(e) => {
                        let _ = conn.query_drop("ROLLBACK;");
                        anyhow::bail!("migration '{name}' failed: {e}");
                    }
                }
            }
        }
    }

    fn rollback_one(&mut self, name: &str, down_sql: &str) -> Result<()> {
        match self {
            Self::Sqlite(conn) => {
                conn.execute_batch("BEGIN TRANSACTION;")?;
                match conn.execute_batch(down_sql) {
                    Ok(()) => {
                        conn.execute(
                            "DELETE FROM _orbita_migrations WHERE name = ?1",
                            rusqlite::params![name],
                        )?;
                        conn.execute_batch("COMMIT;")?;
                        Ok(())
                    }
                    Err(e) => {
                        let _ = conn.execute_batch("ROLLBACK;");
                        anyhow::bail!("rollback '{name}' failed: {e}");
                    }
                }
            }
            #[cfg(feature = "postgres")]
            Self::Postgres(client) => {
                client.batch_execute("BEGIN;")?;
                match client.batch_execute(down_sql) {
                    Ok(()) => {
                        client
                            .execute("DELETE FROM _orbita_migrations WHERE name = $1", &[&name])?;
                        client.batch_execute("COMMIT;")?;
                        Ok(())
                    }
                    Err(e) => {
                        let _ = client.batch_execute("ROLLBACK;");
                        anyhow::bail!(
                            "rollback '{name}' failed: {}",
                            crate::runtime::db::pg_error_text(&e)
                        );
                    }
                }
            }
            #[cfg(feature = "mysql")]
            Self::Mysql(conn) => {
                conn.query_drop("START TRANSACTION;")?;
                match conn.query_drop(down_sql) {
                    Ok(()) => {
                        conn.exec_drop("DELETE FROM _orbita_migrations WHERE name = ?", (name,))?;
                        conn.query_drop("COMMIT;")?;
                        Ok(())
                    }
                    Err(e) => {
                        let _ = conn.query_drop("ROLLBACK;");
                        anyhow::bail!("rollback '{name}' failed: {e}");
                    }
                }
            }
        }
    }
}

/// The dialect of the configured database and the tables and columns it holds right now.
pub fn live_schema(project_dir: &Path) -> Result<(DbDialect, BTreeMap<String, Vec<String>>)> {
    let dialect = DbDialect::from_target(&AppConfig::load(project_dir).database.path);
    let mut db = MigrationDb::open(project_dir)?;
    Ok((dialect, db.live_schema()?))
}

/// Opens the database, takes the migration lock, runs `work`, and gives the lock back.
fn locked<T>(project_dir: &Path, work: impl FnOnce(&mut MigrationDb) -> Result<T>) -> Result<T> {
    let mut db = MigrationDb::open(project_dir)?;
    let file_lock = db.acquire_lock(project_dir)?;
    let out = work(&mut db);
    db.release_lock();
    drop(file_lock);
    out
}

/// Drops every table in the configured database and re-applies the migrations. Returns
/// `(tables dropped, migrations applied)`. An in-memory SQLite database is left alone: each
/// connection has its own, so there is nothing shared to reset.
pub fn reset_database(project_dir: &Path) -> Result<(usize, usize)> {
    let target = AppConfig::load(project_dir).database.path;
    if target == ":memory:" {
        return Ok((0, 0));
    }
    let tables = locked(project_dir, |db| {
        let tables: Vec<String> = db.live_schema()?.into_keys().collect();
        db.drop_tables(&tables)?;
        Ok(tables)
    })?;
    let applied = run_migrations(project_dir)?.len();
    Ok((tables.len(), applied))
}

/// Runs every pending migration in `migrations/*.sql` inside a transaction.
///
/// Only one instance migrates at a time (see `migration_lock`): a second one waits, then finds the
/// work done.
pub fn run_migrations(project_dir: &Path) -> Result<Vec<String>> {
    locked(project_dir, |db| {
        db.ensure_table()?;

        let applied: HashSet<String> = db.load_applied_ordered()?.into_iter().collect();
        let files = list_migration_files(&migrations_dir(project_dir))?;
        let mut newly_applied = Vec::new();

        for (name, path) in files {
            if applied.contains(&name) {
                continue;
            }
            let raw = fs::read_to_string(&path)
                .with_context(|| format!("failed to read migration '{}'", path.display()))?;
            let (up_sql, _) = split_up_down_sql(&raw);
            db.apply_one(&name, &up_sql)?;
            newly_applied.push(name);
        }

        Ok(newly_applied)
    })
}

/// Rolls back the last `steps` applied migrations using the `-- +migrate Down` section.
pub fn rollback_migrations(project_dir: &Path, steps: usize) -> Result<Vec<String>> {
    locked(project_dir, |db| {
        db.ensure_table()?;

        let applied = db.load_applied_ordered()?;
        if applied.is_empty() || steps == 0 {
            return Ok(Vec::new());
        }

        let dir = migrations_dir(project_dir);
        let mut rolled_back = Vec::new();

        for name in applied.into_iter().rev().take(steps) {
            let path = dir.join(&name);
            let raw = fs::read_to_string(&path).with_context(|| {
                format!(
                    "cannot rollback '{name}': migration file '{}' not found",
                    path.display()
                )
            })?;
            let (_, down_sql) = split_up_down_sql(&raw);
            let down = down_sql.ok_or_else(|| {
                anyhow::anyhow!("migration '{name}' has no '-- +migrate Down' section to roll back")
            })?;
            db.rollback_one(&name, &down)?;
            rolled_back.push(name);
        }

        Ok(rolled_back)
    })
}

/// Returns the status of every migration (`applied` vs `pending`).
pub fn migration_status(project_dir: &Path) -> Result<Vec<MigrationStatus>> {
    let mut db = MigrationDb::open(project_dir)?;
    db.ensure_table()?;

    let applied: HashSet<String> = db.load_applied_ordered()?.into_iter().collect();
    let files = list_migration_files(&migrations_dir(project_dir))?;

    Ok(files
        .into_iter()
        .map(|(name, _)| MigrationStatus {
            applied: applied.contains(&name),
            name,
        })
        .collect())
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
    fn generates_runs_tracks_and_rolls_back_migrations() {
        let dir = std::env::temp_dir().join(format!(
            "orbita_mig_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("config.toml"),
            "[database]\npath = \"storage/test.db\"\n",
        )
        .unwrap();

        let p = generate_migration(&dir, "create_items").unwrap();
        fs::write(
            &p,
            "-- +migrate Up\nCREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT);\n-- +migrate Down\nDROP TABLE items;\n",
        )
        .unwrap();

        let applied = run_migrations(&dir).unwrap();
        assert_eq!(applied, vec!["001_create_items.sql"]);

        let status = migration_status(&dir).unwrap();
        assert_eq!(status.len(), 1);
        assert!(status[0].applied);

        let rolled = rollback_migrations(&dir, 1).unwrap();
        assert_eq!(rolled, vec!["001_create_items.sql"]);

        let status2 = migration_status(&dir).unwrap();
        assert!(!status2[0].applied);

        let _ = fs::remove_dir_all(&dir);
    }
}
