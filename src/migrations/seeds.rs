//! Seed history: `seeds/*.tyl` run in name order and each one is recorded in `_orbita_seeds` with
//! the checksum of the file, so a seed that ran is not run again and a seed that was edited after it
//! ran is reported, never run again silently. A project with only `seeds/seed.tyl` (or the older
//! `database/seed.tyl`) has one seed, named `seed`.

use std::collections::BTreeMap;

use sha2::{Digest, Sha256};

use super::*;

/// One seed script on disk.
#[derive(Debug, Clone)]
pub struct SeedFile {
    pub name: String,
    pub path: PathBuf,
    pub checksum: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeedState {
    /// Never ran (or was never recorded).
    Pending,
    /// Ran, and the file is the one that ran.
    Applied,
    /// Ran, and the file has changed since.
    Changed,
}

#[derive(Debug, Clone)]
pub struct SeedStatus {
    pub name: String,
    pub state: SeedState,
}

fn checksum_of(path: &Path) -> Result<String> {
    let bytes =
        fs::read(path).with_context(|| format!("failed to read seed '{}'", path.display()))?;
    Ok(hex::encode(Sha256::digest(bytes)))
}

/// The seed scripts of a project, in the order they run.
pub fn seed_files(project_dir: &Path) -> Result<Vec<SeedFile>> {
    let mut found: Vec<(String, PathBuf)> = Vec::new();
    if let Ok(rd) = fs::read_dir(project_dir.join("seeds")) {
        for entry in rd.flatten() {
            let path = entry.path();
            if path.is_file()
                && path.extension().and_then(|e| e.to_str()) == Some("tyl")
                && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
            {
                found.push((stem.to_string(), path));
            }
        }
    }
    if found.is_empty() {
        let legacy = project_dir.join("database/seed.tyl");
        if legacy.is_file() {
            found.push(("seed".to_string(), legacy));
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
        .into_iter()
        .map(|(name, path)| {
            let checksum = checksum_of(&path)?;
            Ok(SeedFile {
                name,
                path,
                checksum,
            })
        })
        .collect()
}

impl MigrationDb {
    fn ensure_seeds_table(&mut self) -> Result<()> {
        match self {
            Self::Sqlite(conn) => conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS _orbita_seeds (
                    name TEXT PRIMARY KEY,
                    checksum TEXT NOT NULL,
                    batch INTEGER NOT NULL,
                    applied_at TEXT NOT NULL DEFAULT (datetime('now'))
                );",
            )?,
            #[cfg(feature = "postgres")]
            Self::Postgres(client) => client.batch_execute(
                "CREATE TABLE IF NOT EXISTS _orbita_seeds (
                    name TEXT PRIMARY KEY,
                    checksum TEXT NOT NULL,
                    batch INTEGER NOT NULL,
                    applied_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
                );",
            )?,
            #[cfg(feature = "mysql")]
            Self::Mysql(conn) => conn.query_drop(
                "CREATE TABLE IF NOT EXISTS _orbita_seeds (
                    name VARCHAR(255) PRIMARY KEY,
                    checksum VARCHAR(64) NOT NULL,
                    batch INT NOT NULL,
                    applied_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
                );",
            )?,
        }
        Ok(())
    }

    /// `(name, checksum)` of every recorded seed, and the highest batch so far.
    fn load_seeds(&mut self) -> Result<(BTreeMap<String, String>, i64)> {
        let mut map = BTreeMap::new();
        let mut batch = 0i64;
        match self {
            Self::Sqlite(conn) => {
                let mut stmt = conn.prepare("SELECT name, checksum, batch FROM _orbita_seeds")?;
                let rows = stmt.query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                })?;
                for row in rows {
                    let (n, c, b) = row?;
                    map.insert(n, c);
                    batch = batch.max(b);
                }
            }
            #[cfg(feature = "postgres")]
            Self::Postgres(client) => {
                for row in client.query("SELECT name, checksum, batch FROM _orbita_seeds", &[])? {
                    map.insert(row.get::<_, String>(0), row.get::<_, String>(1));
                    batch = batch.max(i64::from(row.get::<_, i32>(2)));
                }
            }
            #[cfg(feature = "mysql")]
            Self::Mysql(conn) => {
                let rows: Vec<(String, String, i64)> =
                    conn.query("SELECT name, checksum, batch FROM _orbita_seeds")?;
                for (n, c, b) in rows {
                    map.insert(n, c);
                    batch = batch.max(b);
                }
            }
        }
        Ok((map, batch))
    }

    fn record_seed(&mut self, name: &str, checksum: &str, batch: i64) -> Result<()> {
        match self {
            Self::Sqlite(conn) => {
                conn.execute(
                    "INSERT OR REPLACE INTO _orbita_seeds (name, checksum, batch) VALUES (?1, ?2, ?3)",
                    rusqlite::params![name, checksum, batch],
                )?;
            }
            #[cfg(feature = "postgres")]
            Self::Postgres(client) => {
                let batch = batch as i32;
                client.execute(
                    "INSERT INTO _orbita_seeds (name, checksum, batch) VALUES ($1, $2, $3) \
                     ON CONFLICT (name) DO UPDATE SET checksum = EXCLUDED.checksum, \
                     batch = EXCLUDED.batch, applied_at = CURRENT_TIMESTAMP",
                    &[&name, &checksum, &batch],
                )?;
            }
            #[cfg(feature = "mysql")]
            Self::Mysql(conn) => {
                conn.exec_drop(
                    "INSERT INTO _orbita_seeds (name, checksum, batch) VALUES (?, ?, ?) \
                     ON DUPLICATE KEY UPDATE checksum = VALUES(checksum), batch = VALUES(batch), \
                     applied_at = CURRENT_TIMESTAMP",
                    (name, checksum, batch),
                )?;
            }
        }
        Ok(())
    }
}

fn state_of(recorded: &BTreeMap<String, String>, file: &SeedFile) -> SeedState {
    match recorded.get(&file.name) {
        None => SeedState::Pending,
        Some(c) if *c == file.checksum => SeedState::Applied,
        Some(_) => SeedState::Changed,
    }
}

/// Every seed on disk with its state. Creates the history table when it is missing.
pub fn seed_status(project_dir: &Path) -> Result<Vec<SeedStatus>> {
    let files = seed_files(project_dir)?;
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let mut db = MigrationDb::open(project_dir)?;
    db.ensure_seeds_table()?;
    let (recorded, _) = db.load_seeds()?;
    Ok(files
        .iter()
        .map(|f| SeedStatus {
            name: f.name.clone(),
            state: state_of(&recorded, f),
        })
        .collect())
}

/// The migration lock, held while seeds run, and the history they are recorded in. Drop it inside
/// `block_in_place`: the PostgreSQL and MySQL clients cannot be dropped on an async thread.
pub struct SeedSession {
    db: MigrationDb,
    file_lock: Option<fs::File>,
    recorded: BTreeMap<String, String>,
    batch: i64,
}

impl SeedSession {
    pub fn open(project_dir: &Path) -> Result<Self> {
        let mut db = MigrationDb::open(project_dir)?;
        let file_lock = db.acquire_lock(project_dir)?;
        db.ensure_seeds_table()?;
        let (recorded, batch) = db.load_seeds()?;
        Ok(Self {
            db,
            file_lock,
            recorded,
            batch: batch + 1,
        })
    }

    pub fn state(&self, file: &SeedFile) -> SeedState {
        state_of(&self.recorded, file)
    }

    pub fn record(&mut self, file: &SeedFile) -> Result<()> {
        self.db
            .record_seed(&file.name, &file.checksum, self.batch)?;
        self.recorded
            .insert(file.name.clone(), file.checksum.clone());
        Ok(())
    }
}

impl Drop for SeedSession {
    fn drop(&mut self) {
        self.db.release_lock();
        drop(self.file_lock.take());
    }
}
