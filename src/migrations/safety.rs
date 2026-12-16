//! What `ob db` shows and keeps before it changes a database: the target it is about to touch,
//! a plan that reads the database without writing to it, and a copy of a SQLite file made with
//! SQLite's online backup (a plain file copy loses rows that are still in the WAL file).

use std::time::{SystemTime, UNIX_EPOCH};

use super::*;

/// `user:password@` and the query string never reach the screen.
fn redact(target: &str) -> String {
    let rest = target.split_once("://").map_or(target, |(_, r)| r);
    let rest = rest.split('?').next().unwrap_or(rest);
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = authority.rsplit('@').next().unwrap_or(authority);
    if path.is_empty() {
        host.to_string()
    } else {
        format!("{host}/{path}")
    }
}

/// The database `ob db` acts on, for a human: driver and file, or driver, host and name.
pub fn describe_target(project_dir: &Path) -> String {
    let target = AppConfig::load(project_dir).database.path;
    match DbDialect::from_target(&target) {
        DbDialect::Sqlite if target == ":memory:" => "SQLite (in memory)".into(),
        DbDialect::Sqlite => format!("SQLite file {target}"),
        DbDialect::Postgres => format!("PostgreSQL {}", redact(&target)),
        DbDialect::Mysql => format!("MySQL {}", redact(&target)),
    }
}

/// The SQLite file of the project, when the database is one and it exists.
fn sqlite_file(project_dir: &Path) -> Option<PathBuf> {
    let target = AppConfig::load(project_dir).database.path;
    if DbDialect::from_target(&target) != DbDialect::Sqlite || target == ":memory:" {
        return None;
    }
    let path = if Path::new(&target).is_absolute() {
        PathBuf::from(&target)
    } else {
        project_dir.join(&target)
    };
    path.is_file().then_some(path)
}

/// Applied and pending migrations, read without creating the database file or the history table.
pub struct MigrationPlan {
    pub applied: Vec<String>,
    pub pending: Vec<String>,
}

pub fn migration_plan(project_dir: &Path) -> Result<MigrationPlan> {
    let target = AppConfig::load(project_dir).database.path;
    let is_file_db = DbDialect::from_target(&target) == DbDialect::Sqlite && target != ":memory:";
    let applied: Vec<String> = if is_file_db && sqlite_file(project_dir).is_none() {
        Vec::new()
    } else {
        let mut db = MigrationDb::open(project_dir)?;
        if db.live_schema()?.contains_key("_orbita_migrations") {
            db.load_applied_ordered()?
        } else {
            Vec::new()
        }
    };
    let have: HashSet<&String> = applied.iter().collect();
    let pending = list_migration_files(&migrations_dir(project_dir))?
        .into_iter()
        .map(|(name, _)| name)
        .filter(|n| !have.contains(n))
        .collect();
    Ok(MigrationPlan { applied, pending })
}

/// The file name the next migration called `raw_name` will get, such as `004_alter_posts.sql`.
pub fn next_migration_name(project_dir: &Path, raw_name: &str) -> String {
    let n = list_migration_files(&migrations_dir(project_dir)).map_or(0, |f| f.len()) + 1;
    let clean = raw_name
        .trim()
        .to_ascii_lowercase()
        .replace(['-', ' '], "_");
    format!("{n:03}_{clean}.sql")
}

/// `YYYYMMDD-HHMMSS` in UTC.
fn stamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let (days, rem) = ((secs / 86_400) as i64, secs % 86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}{month:02}{day:02}-{:02}{:02}{:02}",
        rem / 3_600,
        (rem % 3_600) / 60,
        rem % 60
    )
}

/// Copies the SQLite database to `storage/backups/<name>-<time>.db` with the online backup API.
/// `Ok(None)` when the database is not a SQLite file or does not exist yet: there is nothing to keep.
pub fn backup_sqlite(project_dir: &Path) -> Result<Option<PathBuf>> {
    let Some(source) = sqlite_file(project_dir) else {
        return Ok(None);
    };
    let dir = project_dir.join("storage/backups");
    fs::create_dir_all(&dir)?;
    let stem = source
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("database");
    let dest = dir.join(format!("{stem}-{}.db", stamp()));
    let from = Connection::open(&source)
        .with_context(|| format!("failed to open '{}' for backup", source.display()))?;
    let mut to = Connection::open(&dest)
        .with_context(|| format!("failed to create the backup '{}'", dest.display()))?;
    let backup = rusqlite::backup::Backup::new(&from, &mut to)?;
    backup
        .run_to_completion(256, std::time::Duration::from_millis(0), None)
        .context("the SQLite backup did not finish")?;
    Ok(Some(dest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_connection_url_loses_its_credentials_and_query() {
        assert_eq!(
            redact("postgres://u:p%40ss@db.example:5432/app?sslmode=require"),
            "db.example:5432/app"
        );
        assert_eq!(redact("mysql://root@localhost/shop"), "localhost/shop");
    }

    #[test]
    fn the_stamp_is_a_utc_date_and_time() {
        let s = stamp();
        assert_eq!(s.len(), 15, "{s}");
        assert_eq!(&s[8..9], "-");
        assert!(s[..4].parse::<u32>().unwrap() >= 2026);
    }
}
