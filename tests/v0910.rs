//! Integration tests for Orbita 0.9.10 (RT-01 migrations in `ob test`, TS-02 coverage/LCOV).

use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn ob() -> Command {
    Command::new(env!("CARGO_BIN_EXE_ob"))
}

fn temp_project(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir =
        std::env::temp_dir().join(format!("orbita-v0910-{tag}-{}-{nanos}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn ob_test_applies_migrations_automatically_and_respects_no_migrate() {
    let dir = temp_project("rt01");
    fs::write(
        dir.join("ob.toml"),
        "[package]\nname = \"rt01\"\nversion = \"0.1.0\"\n\n[permissions]\nallow_all = true\n",
    )
    .unwrap();
    fs::write(
        dir.join("config.test.toml"),
        "[database]\npath = \":memory:\"\n",
    )
    .unwrap();
    fs::create_dir_all(dir.join("migrations")).unwrap();
    fs::write(
        dir.join("migrations/001_create_widgets.sql"),
        "CREATE TABLE widgets (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL);\n",
    )
    .unwrap();
    fs::create_dir_all(dir.join("tests")).unwrap();
    fs::write(
        dir.join("tests/widgets_test.tyl"),
        r#"
local db = require("ob:db").default()
test("reads table created only by migration", function()
    db:exec("INSERT INTO widgets (name) VALUES (?)", { "sprocket" })
    local rows = db:query("SELECT name FROM widgets")
    expect(#rows).to_be(1)
    expect(rows[1].name).to_be("sprocket")
end)
"#,
    )
    .unwrap();

    // Plain `ob test` applies migrations automatically.
    let ok = ob().current_dir(&dir).arg("test").output().unwrap();
    assert!(
        ok.status.success(),
        "ob test failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&ok.stdout),
        String::from_utf8_lossy(&ok.stderr)
    );

    // `--no-migrate` skips migrations, so querying `widgets` fails.
    let skipped = ob()
        .current_dir(&dir)
        .args(["test", "--no-migrate"])
        .output()
        .unwrap();
    assert!(
        !skipped.status.success(),
        "ob test --no-migrate unexpectedly passed"
    );

    // A broken migration fails the run and names the migration file.
    fs::write(
        dir.join("migrations/002_broken.sql"),
        "CREATE TABL broken_syntax (id INT);\n",
    )
    .unwrap();
    let broken = ob().current_dir(&dir).arg("test").output().unwrap();
    assert!(!broken.status.success());
    let stderr = String::from_utf8_lossy(&broken.stderr);
    assert!(
        stderr.contains("002_broken.sql"),
        "broken migration error did not name the file: {stderr}"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn ob_test_coverage_reports_lines_and_writes_lcov() {
    let dir = temp_project("ts02");
    fs::write(
        dir.join("ob.toml"),
        "[package]\nname = \"ts02\"\nversion = \"0.1.0\"\n\n[permissions]\nallow_all = true\n",
    )
    .unwrap();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("src/math.tyl"),
        r#"local M = {}
function M.classify(n)
    if n > 0 then
        return "pos"
    else
        return "nonpos"
    end
end
return M
"#,
    )
    .unwrap();
    fs::write(
        dir.join("src/math_test.tyl"),
        r#"local math = require("math")
test("positive branch", function()
    expect(math.classify(5)).to_be("pos")
end)
"#,
    )
    .unwrap();

    let lcov_path = dir.join("coverage.lcov");
    let out = ob()
        .current_dir(&dir)
        .args(["test", "--coverage", "--lcov", lcov_path.to_str().unwrap()])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "ob test --coverage failed:\nstdout: {stdout}\nstderr: {stderr}"
    );
    assert!(
        stdout.contains("Coverage:"),
        "missing Coverage header:\n{stdout}"
    );
    assert!(
        stdout.contains("math.tyl"),
        "missing math.tyl in coverage:\n{stdout}"
    );

    let lcov = fs::read_to_string(&lcov_path).expect("lcov file should be written");

    // `--json` writes the lcov file too.
    fs::remove_file(&lcov_path).unwrap();
    let out = ob()
        .current_dir(&dir)
        .args([
            "test",
            "--json",
            "--coverage",
            "--lcov",
            lcov_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(lcov_path.exists(), "--json skipped the lcov file");
    assert!(
        lcov.contains("SF:") && lcov.contains("math.tyl"),
        "lcov:\n{lcov}"
    );
    assert!(
        lcov.contains("DA:") && lcov.contains("end_of_record"),
        "lcov:\n{lcov}"
    );

    let _ = fs::remove_dir_all(&dir);
}
