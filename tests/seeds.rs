//! `ob db seed`, `ob db prepare` and `ob db status` with the seed history.

use std::path::PathBuf;
use std::process::Command;

struct Project {
    dir: PathBuf,
}

impl Project {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("ob-seeds-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("seeds")).unwrap();
        std::fs::write(
            dir.join("config.toml"),
            "[database]\npath = \"storage/app.db\"\n",
        )
        .unwrap();
        Project { dir }
    }

    fn run(&self, args: &[&str]) -> (bool, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_ob"))
            .args(args)
            .current_dir(&self.dir)
            .env("NO_COLOR", "1")
            // The commands that change a database ask first; a test run has no terminal and no one to ask.
            .env("CI", "1")
            .output()
            .expect("failed to run ob");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.success(), text)
    }

    fn ok(&self, args: &[&str]) -> String {
        let (ok, text) = self.run(args);
        assert!(ok, "`ob {}` failed:\n{text}", args.join(" "));
        text
    }

    /// A seed that adds one row, tagged with `tag`, to the table `log`.
    fn seed(&self, file: &str, tag: &str) {
        std::fs::write(
            self.dir.join(file),
            format!(
                "local conn = require(\"ob:db\").default()\nconn:exec(\"CREATE TABLE IF NOT EXISTS log (tag TEXT)\")\nconn:exec(\"INSERT INTO log (tag) VALUES ('{tag}')\")\n"
            ),
        )
        .unwrap();
    }

    fn tags(&self) -> Vec<String> {
        let conn = rusqlite::Connection::open(self.dir.join("storage/app.db")).unwrap();
        let mut stmt = conn.prepare("SELECT tag FROM log ORDER BY rowid").unwrap();
        stmt.query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }
}

#[test]
fn a_seed_runs_once_and_a_second_file_runs_on_its_own() {
    let p = Project::new("once");
    p.seed("seeds/a.tyl", "a");
    let first = p.ok(&["db", "seed"]);
    assert!(first.contains("[OK] a"), "{first}");
    assert_eq!(p.tags(), ["a"]);

    let again = p.ok(&["db", "seed"]);
    assert!(
        again.contains("already ran") && again.contains("Nothing to seed"),
        "{again}"
    );
    assert_eq!(p.tags(), ["a"], "the second run changed the data");

    p.seed("seeds/b.tyl", "b");
    let third = p.ok(&["db", "seed"]);
    assert!(
        third.contains("[OK] b") && third.contains("already ran"),
        "{third}"
    );
    assert_eq!(p.tags(), ["a", "b"]);

    let status = p.ok(&["db", "status"]);
    assert!(
        status.contains("Seeds:")
            && status.contains("[applied] a")
            && status.contains("[applied] b"),
        "{status}"
    );
}

#[test]
fn a_changed_seed_is_reported_and_only_force_runs_it_again() {
    let p = Project::new("changed");
    p.seed("seeds/a.tyl", "one");
    p.ok(&["db", "seed"]);

    p.seed("seeds/a.tyl", "two");
    let out = p.ok(&["db", "seed"]);
    assert!(out.contains("changed since it ran"), "{out}");
    assert_eq!(p.tags(), ["one"], "a changed seed must not run silently");
    assert!(p.ok(&["db", "status"]).contains("[changed] a"));
    // `doctor` fails on the missing ob.toml of this bare project; its seeds line is what matters.
    let (_, doctor) = p.run(&["doctor"]);
    assert!(doctor.contains("changed since they ran"), "{doctor}");

    let forced = p.ok(&["db", "seed", "--only", "a", "--force"]);
    assert!(forced.contains("[OK] a"), "{forced}");
    assert_eq!(p.tags(), ["one", "two"]);
    assert!(p.ok(&["db", "status"]).contains("[applied] a"));

    let (ok, text) = p.run(&["db", "seed", "--only", "nope"]);
    assert!(!ok && text.contains("no seed named 'nope'"), "{text}");
}

#[test]
fn an_old_single_file_project_is_unchanged_by_prepare() {
    let p = Project::new("legacy");
    std::fs::remove_dir_all(p.dir.join("seeds")).unwrap();
    std::fs::create_dir_all(p.dir.join("database")).unwrap();
    std::fs::create_dir_all(p.dir.join("migrations")).unwrap();
    std::fs::write(
        p.dir.join("migrations/001_log.sql"),
        "-- +migrate Up\nCREATE TABLE log (tag TEXT);\n-- +migrate Down\nDROP TABLE log;\n",
    )
    .unwrap();
    std::fs::write(
        p.dir.join("database/seed.tyl"),
        "require(\"ob:db\").default():exec(\"INSERT INTO log (tag) VALUES ('x')\")\n",
    )
    .unwrap();

    let first = p.ok(&["db", "prepare"]);
    assert!(
        first.contains("Seed: ran ") && first.contains("seed.tyl"),
        "{first}"
    );
    assert_eq!(p.tags(), ["x"]);
    let second = p.ok(&["db", "prepare"]);
    assert!(
        second.contains("Seed: skipped (database already initialised)."),
        "{second}"
    );
    assert_eq!(p.tags(), ["x"]);
    // `prepare` recorded the seed under the name `seed`, so `ob db seed` does not run it again.
    assert!(p.ok(&["db", "seed"]).contains("Nothing to seed"));
    assert_eq!(p.tags(), ["x"]);
}

// ---------------------------------------------------------------------------------------------
// DB-01: the questions, `--dry-run` and the backups
// ---------------------------------------------------------------------------------------------

impl Project {
    /// Runs `ob` the way a script does: no terminal and no `CI` variable.
    fn script(&self, args: &[&str]) -> (bool, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_ob"))
            .args(args)
            .current_dir(&self.dir)
            .env("NO_COLOR", "1")
            .env_remove("CI")
            .stdin(std::process::Stdio::null())
            .output()
            .expect("failed to run ob");
        (
            out.status.success(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
        )
    }

    fn with_migration(&self) {
        std::fs::create_dir_all(self.dir.join("migrations")).unwrap();
        std::fs::write(
            self.dir.join("migrations/001_log.sql"),
            "-- +migrate Up\nCREATE TABLE log (tag TEXT);\n-- +migrate Down\nDROP TABLE log;\n",
        )
        .unwrap();
    }

    fn db_exists(&self) -> bool {
        self.dir.join("storage/app.db").exists()
    }
}

#[test]
fn without_a_terminal_and_without_ci_a_database_change_needs_yes() {
    let p = Project::new("yes");
    p.with_migration();
    for args in [&["db", "migrate"][..], &["db", "prepare"][..]] {
        let (ok, text) = p.script(args);
        assert!(!ok && text.contains("--yes"), "{args:?}: {text}");
        assert!(
            text.contains("apply: 001_log.sql"),
            "the plan is shown: {text}"
        );
        assert!(!p.db_exists(), "{args:?} created the database");
    }
    let (ok, text) = p.script(&["db", "migrate", "--yes"]);
    assert!(ok && text.contains("Applied 1 migration(s)"), "{text}");
    assert!(
        text.contains("Target: SQLite file storage/app.db"),
        "{text}"
    );

    p.seed("seeds/a.tyl", "a");
    let (ok, text) = p.script(&["db", "seed"]);
    assert!(!ok && text.contains("--yes"), "{text}");
    assert!(p.script(&["db", "seed", "--yes"]).0);
    // Nothing left to seed: nothing to ask either.
    assert!(p.script(&["db", "seed"]).0);

    let (ok, text) = p.script(&["db", "rollback"]);
    assert!(!ok && text.contains("roll back: 001_log.sql"), "{text}");
    assert!(p.script(&["db", "rollback", "--yes"]).0);
    // With CI set the same commands run unattended.
    let out = Command::new(env!("CARGO_BIN_EXE_ob"))
        .args(["db", "migrate"])
        .current_dir(&p.dir)
        .env("CI", "true")
        .output()
        .unwrap();
    assert!(out.status.success());
    // Nothing pending: there is nothing to ask.
    assert!(p.script(&["db", "migrate"]).0);
}

#[test]
fn dry_run_changes_nothing() {
    let p = Project::new("dry");
    p.with_migration();
    let (ok, text) = p.script(&["db", "migrate", "--dry-run"]);
    assert!(
        ok && text.contains("apply: 001_log.sql") && text.contains("Dry run"),
        "{text}"
    );
    assert!(!p.db_exists(), "a dry run created the database");
    let (ok, text) = p.script(&["db", "prepare", "--dry-run"]);
    assert!(ok && text.contains("apply: 001_log.sql"), "{text}");
    assert!(!p.db_exists());

    p.ok(&["db", "migrate"]);
    let before = std::fs::read(p.dir.join("storage/app.db")).unwrap();
    let (ok, text) = p.script(&["db", "rollback", "--dry-run"]);
    assert!(ok && text.contains("roll back: 001_log.sql"), "{text}");
    assert_eq!(before, std::fs::read(p.dir.join("storage/app.db")).unwrap());
    assert!(p.ok(&["db", "status"]).contains("[applied] 001_log.sql"));
}

#[test]
fn a_migration_keeps_a_backup_of_a_sqlite_database_that_has_the_wal_rows() {
    let p = Project::new("backup");
    p.with_migration();
    p.ok(&["db", "migrate"]);
    // A second migration on a database with rows, some of them still in the WAL file.
    let conn = rusqlite::Connection::open(p.dir.join("storage/app.db")).unwrap();
    conn.pragma_update(None, "journal_mode", "WAL").unwrap();
    conn.execute("INSERT INTO log (tag) VALUES ('kept')", [])
        .unwrap();
    std::fs::write(
        p.dir.join("migrations/002_more.sql"),
        "-- +migrate Up\nALTER TABLE log ADD COLUMN extra TEXT;\n-- +migrate Down\nSELECT 1;\n",
    )
    .unwrap();
    // Windows prints the file name after a backslash.
    let out = p.ok(&["db", "migrate"]).replace('\\', "/");
    assert!(out.contains("Backup: storage/backups/"), "{out}");
    drop(conn);

    let backups: Vec<_> = std::fs::read_dir(p.dir.join("storage/backups"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    let copy = backups
        .iter()
        .find(|f| f.extension().is_some_and(|e| e == "db"))
        .unwrap();
    let copy = rusqlite::Connection::open(copy).unwrap();
    let tag: String = copy
        .query_row("SELECT tag FROM log", [], |r| r.get(0))
        .unwrap();
    assert_eq!(tag, "kept", "the backup lost a row written in WAL mode");
    let cols: i64 = copy
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('log') WHERE name = 'extra'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(cols, 0, "the backup was taken after the migration");

    // `--no-backup` skips it, and `ob db backup` makes one on request.
    std::fs::write(
        p.dir.join("migrations/003_again.sql"),
        "-- +migrate Up\nALTER TABLE log ADD COLUMN more TEXT;\n-- +migrate Down\nSELECT 1;\n",
    )
    .unwrap();
    let before = std::fs::read_dir(p.dir.join("storage/backups"))
        .unwrap()
        .count();
    p.ok(&["db", "migrate", "--no-backup"]);
    assert_eq!(
        std::fs::read_dir(p.dir.join("storage/backups"))
            .unwrap()
            .count(),
        before
    );
    std::thread::sleep(std::time::Duration::from_millis(1100));
    assert!(
        p.ok(&["db", "backup"])
            .replace('\\', "/")
            .contains("Backup written to storage/backups/")
    );
    assert_eq!(
        std::fs::read_dir(p.dir.join("storage/backups"))
            .unwrap()
            .count(),
        before + 1
    );
}

#[test]
fn backup_says_when_a_database_is_not_sqlite() {
    let p = Project::new("pgbackup");
    std::fs::write(
        p.dir.join("config.toml"),
        "[database]\npath = \"postgres://user:secret@db.example:5432/app\"\n",
    )
    .unwrap();
    let (ok, text) = p.run(&["db", "backup"]);
    assert!(
        !ok && text.contains("pg_dump") && text.contains("db.example:5432/app"),
        "{text}"
    );
    assert!(
        !text.contains("secret"),
        "the password reached the screen: {text}"
    );
}
