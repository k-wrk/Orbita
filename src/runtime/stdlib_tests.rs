//! Behavioural tests for the small `ob:*` modules (fs, path, env, json, process, sqlite, i18n).

use std::path::PathBuf;

use crate::permissions::Permissions;
use crate::runtime::OrbRuntime;

fn rt_all() -> OrbRuntime {
    OrbRuntime::new(
        PathBuf::from("."),
        Permissions::allow_all(),
        None,
        Vec::new(),
    )
    .unwrap()
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ob-std-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[tokio::test]
async fn fs_roundtrip_and_stat() {
    let d = tmp("fs");
    let dir = d.to_string_lossy().replace('\\', "/");
    let script = format!(
        r#"
        local fs = require("ob:fs")
        local base = "{dir}"
        fs.mkdir(base .. "/sub")
        fs.write_file(base .. "/sub/a.txt", "hello")
        assert(fs.exists(base .. "/sub/a.txt"))
        assert(fs.read_file(base .. "/sub/a.txt") == "hello")
        local names = fs.read_dir(base .. "/sub")
        assert(#names == 1 and names[1] == "a.txt")
        local st = fs.stat(base .. "/sub/a.txt")
        assert(st.size == 5 and st.is_file and not st.is_dir)
        fs.remove(base .. "/sub/a.txt")
        assert(not fs.exists(base .. "/sub/a.txt"))
    "#
    );
    rt_all().eval_source(&script, "@fs").await.unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

#[tokio::test]
async fn fs_respects_the_permission_sandbox() {
    let rt = OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new()).unwrap();
    rt.eval_source(
        r#"
        local fs = require("ob:fs")
        local ok = pcall(fs.read_file, "/etc/hosts")
        assert(not ok, "read must be denied by default")
        local ok2 = pcall(fs.write_file, "/tmp/ob-denied.txt", "x")
        assert(not ok2, "write must be denied by default")
    "#,
        "@fs_denied",
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn path_json_and_env_helpers() {
    rt_all()
        .eval_source(
            r#"
        local path, json, env = require("ob:path"), require("ob:json"), require("ob:env")
        assert(path.join("a", "b", "c.txt"):gsub("\\", "/") == "a/b/c.txt") -- Windows joins with a backslash
        assert(path.dirname("/x/y/z.lua") == "/x/y")
        assert(path.basename("/x/y/z.lua") == "z.lua")
        assert(path.ext("z.lua") == "lua" or path.ext("z.lua") == ".lua")

        local s = json.encode({ a = 1, b = { true, "x" } })
        local back = json.decode(s)
        assert(back.a == 1 and back.b[1] == true and back.b[2] == "x")
        assert(json.encode_pretty({ a = 1 }):find("\n"))
        assert(not pcall(json.decode, "{not json"))

        assert(type(env.cwd()) == "string")
        assert(env.get("__ORBITA_SURELY_UNSET_VAR__") == nil)
        assert(type(env.all()) == "table")
    "#,
            "@helpers",
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn process_exec_runs_programs_only_when_allowed() {
    rt_all()
        .eval_source(
            r#"
        local process = require("ob:process")
        local r = process.exec("echo", { "orbita" })
        assert(r.ok and r.code == 0 and r.stdout:find("orbita"))
        local bad = process.exec("sh", { "-c", "exit 3" })
        assert(not bad.ok and bad.code == 3)
        assert(not pcall(process.exec, "definitely-not-a-program-xyz"))
    "#,
            "@process",
        )
        .await
        .unwrap();
    let rt = OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new()).unwrap();
    rt.eval_source(
        r#"
        local ok = pcall(require("ob:process").exec, "echo", { "x" })
        assert(not ok, "exec must be denied without --allow-run")
    "#,
        "@process_denied",
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn sqlite_memory_exec_query_and_params() {
    rt_all()
        .eval_source(
            r#"
        local sqlite = require("ob:sqlite")
        local db = sqlite.open()
        db:exec("CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT, score REAL)")
        assert(db:exec("INSERT INTO t (name, score) VALUES (?, ?)", { "ana", 1.5 }) == 1)
        db:exec("INSERT INTO t (name, score) VALUES (?, ?)", { "bob", 2 })
        local rows = db:query("SELECT name, score FROM t WHERE score > ? ORDER BY name", { 1 })
        assert(#rows == 2 and rows[1].name == "ana" and rows[2].name == "bob")
        -- a hostile value is bound, never interpolated
        db:exec("INSERT INTO t (name) VALUES (?)", { "x'); DROP TABLE t; --" })
        assert(#db:query("SELECT * FROM t") == 3)
        db:close()
    "#,
            "@sqlite",
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn i18n_loads_catalogs_and_interpolates() {
    rt_all()
        .eval_source(
            r#"
        local i18n = require("ob:i18n")
        i18n.load("pt-BR", { greet = "Olá, :name!", nested = { k = "ok" } })
        i18n.load("en", { greet = "Hello, :name!" })
        assert(i18n.t("greet", { name = "Ana" }, "pt-BR") == "Olá, Ana!")
        assert(i18n.t("nested.k", nil, "pt-BR") == "ok")
        assert(i18n.t("missing.key", nil, "en") == "missing.key")
        i18n.set_locale("en")
        assert(i18n.locale() == "en")
        assert(i18n.t("greet", { name = "Bob" }) == "Hello, Bob!")
    "#,
            "@i18n",
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn a_thrown_table_prints_its_fields_and_stays_the_same_table() {
    let rt = rt_all();
    let uncaught = rt
        .eval_source(
            "error({ code = 'E_PAY', message = 'card expired', retry = false })",
            "@thrown.tyl",
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(
        uncaught.contains("card expired (code=\"E_PAY\", retry=false)"),
        "{uncaught}"
    );
    assert!(!uncaught.contains("table: 0x"), "{uncaught}");

    // A caught error is the table that was thrown, and a string keeps the position of its caller.
    rt.eval_source(
        r#"
        local t = { code = 7 }
        local ok, e = pcall(error, t)
        assert(not ok and e == t and e.code == 7)
        local _, s = pcall(function() error("boom") end)
        assert(s:find("boom", 1, true) and s:find(":", 1, true), s)
        local _, s2 = pcall(function() error("plain", 0) end)
        assert(s2 == "plain", s2)
        local meta = setmetatable({ message = "mine" }, { __tostring = function() return "custom" end })
        local _, m = pcall(error, meta)
        assert(tostring(m) == "custom")
        "#,
        "@caught.tyl",
    )
    .await
    .unwrap();
}
