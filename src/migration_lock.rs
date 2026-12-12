//! One instance migrates at a time.
//!
//! Two deploys that start together both read "nothing applied" and both try to apply the same
//! migration. Every command that changes the schema (`ob db migrate`, `rollback`, `prepare`,
//! `test --reset`) takes this lock first, and a second instance waits for the first to finish,
//! then finds the work done.
//!
//! * PostgreSQL: a session advisory lock (`pg_try_advisory_lock`).
//! * MySQL: a named lock (`GET_LOCK`).
//! * SQLite: an exclusive lock on `<database>.migrate.lock` next to the database file.
//!
//! The wait is bounded (`ORBITA_MIGRATION_LOCK_TIMEOUT` seconds, 120 by default) and says so, so a
//! crashed instance never wedges a deploy: the database releases its lock when the connection
//! closes and the operating system releases the file lock when the process ends.

use std::fs::{File, OpenOptions, TryLockError};
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

/// The advisory lock number shared by every Orbita instance (the bytes of "ORBITAMG").
pub const PG_LOCK_KEY: i64 = 0x4F52_4249_5441_4D47;
/// The name of the MySQL lock.
pub const MYSQL_LOCK_NAME: &str = "orbita_migrations";

const POLL: Duration = Duration::from_millis(200);

/// How long to wait for another instance, in seconds.
pub fn timeout() -> Duration {
    let secs = std::env::var("ORBITA_MIGRATION_LOCK_TIMEOUT")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(120);
    Duration::from_secs(secs)
}

fn waiting_notice(timeout: Duration) {
    eprintln!(
        "Another instance is applying migrations; waiting for it (up to {}s)...",
        timeout.as_secs()
    );
}

pub fn timed_out(timeout: Duration) -> anyhow::Error {
    anyhow::anyhow!(
        "gave up after {}s waiting for another instance to finish migrating. \
         If none is running, the lock is released when its connection ends; \
         raise ORBITA_MIGRATION_LOCK_TIMEOUT for very long migrations.",
        timeout.as_secs()
    )
}

/// Polls `try_once` until it reports the lock as taken, or the timeout passes.
pub fn wait_for(timeout: Duration, mut try_once: impl FnMut() -> Result<bool>) -> Result<()> {
    let started = Instant::now();
    let mut told = false;
    loop {
        if try_once()? {
            return Ok(());
        }
        if started.elapsed() >= timeout {
            return Err(timed_out(timeout));
        }
        if !told {
            waiting_notice(timeout);
            told = true;
        }
        std::thread::sleep(POLL);
    }
}

/// Takes the SQLite migration lock: an exclusive lock on a file beside the database. The lock is
/// held for as long as the returned file is alive.
pub fn lock_file(database: &Path, timeout: Duration) -> Result<File> {
    let mut name = database.as_os_str().to_owned();
    name.push(".migrate.lock");
    let path = std::path::PathBuf::from(name);
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .with_context(|| format!("failed to open the lock file '{}'", path.display()))?;
    wait_for(timeout, || match file.try_lock() {
        Ok(()) => Ok(true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(e)) => bail!("failed to lock '{}': {e}", path.display()),
    })?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("ob-mlock-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_second_instance_waits_then_gives_up_and_proceeds_after_release() {
        let dir = tmp("file");
        let db = dir.join("app.db");
        let first = lock_file(&db, Duration::from_secs(1)).unwrap();

        // Held: the second one waits for the whole (short) timeout and says so.
        let started = Instant::now();
        let err = lock_file(&db, Duration::from_millis(500)).unwrap_err();
        assert!(started.elapsed() >= Duration::from_millis(500));
        assert!(
            err.to_string()
                .contains("waiting for another instance to finish migrating"),
            "{err}"
        );

        // Released: the next one gets it at once.
        drop(first);
        let started = Instant::now();
        let again = lock_file(&db, Duration::from_secs(1)).unwrap();
        assert!(started.elapsed() < Duration::from_millis(400));
        drop(again);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn it_waits_for_a_lock_that_is_released_meanwhile() {
        let dir = tmp("handoff");
        let db = dir.join("app.db");
        let first = lock_file(&db, Duration::from_secs(1)).unwrap();
        let releaser = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(600));
            drop(first);
        });
        let started = Instant::now();
        let second = lock_file(&db, Duration::from_secs(5)).unwrap();
        assert!(started.elapsed() >= Duration::from_millis(500));
        drop(second);
        releaser.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_timeout_comes_from_the_environment_with_a_default() {
        // Only the default is checked here: setting the variable would leak into other tests.
        if std::env::var("ORBITA_MIGRATION_LOCK_TIMEOUT").is_err() {
            assert_eq!(timeout(), Duration::from_secs(120));
        }
    }
}
