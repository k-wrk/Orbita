//! `--json` on the verification commands: `ob lint`, `ob db status` and `ob test`.

use std::path::PathBuf;
use std::process::Command;

fn project(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ob-json-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("config.toml"),
        "[database]\npath = \"storage/app.db\"\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("ob.toml"),
        "[package]\nname = \"j\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    dir
}

fn ob(dir: &PathBuf, args: &[&str]) -> (bool, serde_json::Value, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_ob"))
        .args(args)
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .env("CI", "1")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let json = serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("stdout is not one JSON document ({e}):\n{stdout}"));
    (
        out.status.success(),
        json,
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

#[test]
fn lint_json_lists_the_findings_and_says_what_it_did_not_check() {
    let dir = project("lint");
    std::fs::write(dir.join("a.tyl"), "local m = { a = 1, a = 2 }\n").unwrap();
    let (ok, j, stderr) = ob(&dir, &["lint", "--json"]);
    assert!(ok, "warnings do not fail: {stderr}");
    assert_eq!(j["ok"], true);
    assert_eq!(j["warnings"], 1);
    assert_eq!(j["items"][0]["status"], "warning");
    assert!(j["items"][0]["name"].as_str().unwrap().contains("W007"));
    assert!(stderr.is_empty(), "nothing else is printed: {stderr}");
    let nv = j["summary"]["not_verified"].to_string();
    assert!(nv.contains("no templates"), "{nv}");

    let out = Command::new(env!("CARGO_BIN_EXE_ob"))
        .args(["lint"])
        .current_dir(&dir)
        .env("NO_COLOR", "1")
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("Not checked:"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn db_status_json_lists_migrations_and_seeds() {
    let dir = project("db");
    std::fs::create_dir_all(dir.join("migrations")).unwrap();
    std::fs::write(
        dir.join("migrations/0001_t.sql"),
        "-- up\nCREATE TABLE t (id INTEGER);\n-- down\nDROP TABLE t;\n",
    )
    .unwrap();
    let (ok, j, _) = ob(&dir, &["db", "status", "--json"]);
    assert!(ok);
    assert_eq!(j["ok"], false, "one migration is pending");
    assert_eq!(j["items"][0]["status"], "pending");
    let out = Command::new(env!("CARGO_BIN_EXE_ob"))
        .args(["db", "migrate", "--yes"])
        .current_dir(&dir)
        .env("CI", "1")
        .output()
        .unwrap();
    assert!(out.status.success());
    let (_, j, _) = ob(&dir, &["db", "status", "--json"]);
    assert_eq!(j["ok"], true);
    assert_eq!(j["items"][0]["status"], "applied");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn test_json_counts_tests_prints_nothing_else_and_keeps_the_exit_code() {
    let dir = project("test");
    std::fs::write(
        dir.join("a_test.lua"),
        "test(\"adds\", function() assert(1 + 1 == 2) end)\ntest(\"breaks\", function() assert(false, \"boom\") end)\n",
    )
    .unwrap();
    let (ok, j, _) = ob(&dir, &["test", "--json", "--allow-all"]);
    assert!(!ok, "a failing test keeps the exit code 1");
    assert_eq!(j["ok"], false);
    assert_eq!(
        (
            j["passed"].clone(),
            j["failed"].clone(),
            j["skipped"].clone()
        ),
        (1.into(), 1.into(), 0.into())
    );
    let items = j["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert!(
        items
            .iter()
            .any(|t| t["status"] == "failed" && t["message"].as_str().unwrap().contains("boom"))
    );
    assert!(j["summary"]["not_verified"].to_string().contains("browser"));

    std::fs::write(
        dir.join("a_test.lua"),
        "test(\"adds\", function() assert(true) end)\n",
    )
    .unwrap();
    let (ok, j, _) = ob(&dir, &["test", "--json", "--allow-all"]);
    assert!(ok);
    assert_eq!(j["failed"], 0);
    let out = Command::new(env!("CARGO_BIN_EXE_ob"))
        .args(["test", "--allow-all"])
        .current_dir(&dir)
        .env("NO_COLOR", "1")
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("Not verified:"));
    let _ = std::fs::remove_dir_all(dir);
}
