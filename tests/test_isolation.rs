//! `ob test` gives every test file its own copy of the migrated database.

use std::process::Command;

#[test]
fn two_test_files_create_the_same_table_and_see_only_their_own_rows() {
    let dir = std::env::temp_dir().join(format!("ob-iso-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("migrations")).unwrap();
    std::fs::write(
        dir.join("ob.toml"),
        "[package]\nname = \"iso\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("migrations/0001_init.sql"),
        "-- up\nCREATE TABLE seed_t (id INTEGER PRIMARY KEY, n TEXT);\n-- down\nDROP TABLE seed_t;\n",
    )
    .unwrap();
    for name in ["a", "b"] {
        std::fs::write(
            dir.join(format!("{name}_test.lua")),
            r#"local db = require("ob:db")
test("a table of this file and a row of this file", function()
    local conn = db.default()
    conn:exec("CREATE TABLE same_name (id INTEGER)")
    conn:exec("INSERT INTO seed_t (n) VALUES ('x')")
    assert(conn:query("SELECT count(*) AS c FROM seed_t")[1].c == 1, "saw a row of another file")
end)
"#,
        )
        .unwrap();
    }
    let out = Command::new(env!("CARGO_BIN_EXE_ob"))
        .args(["test", "--allow-all"])
        .current_dir(&dir)
        .env("NO_COLOR", "1")
        .env("ORBITA_DB", ":memory:")
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "{text}");
    assert!(text.contains("2 passed, 0 failed"), "{text}");
    let _ = std::fs::remove_dir_all(dir);
}
