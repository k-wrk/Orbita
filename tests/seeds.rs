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
