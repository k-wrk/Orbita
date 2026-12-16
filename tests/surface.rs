//! The frozen public surface, recorded.
//!
//! At 1.0 the `ob:*` modules, the `ctx` methods, the configuration schema, the CLI and the
//! `ob:db` method names are a contract. This test writes that surface down in
//! `tests/snapshots/surface.txt` and fails when it changes, so a rename or a removal is a
//! decision, not an accident.
//!
//! Intentional change (adding or removing something on purpose):
//!
//! ```text
//! UPDATE_SURFACE=1 cargo test --test surface
//! ```
//!
//! then review the diff of `surface.txt` and mention it in `CHANGELOG.md`. Removing or renaming
//! anything is breaking: it needs a deprecation first and a major version.
//!
//! The `[userdata]` section is maintained by hand. Objects such as a database connection are
//! opaque to Lua, so their methods cannot be listed: the test checks that every method written
//! there still exists, which is what catches a removal or a rename. Adding a method needs a line
//! added by hand.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use orbita::permissions::Permissions;
use orbita::runtime::OrbRuntime;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn snapshot_path() -> PathBuf {
    root().join("tests/snapshots/surface.txt")
}

fn run_lua(script: &str) -> String {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let runtime = OrbRuntime::new(root(), Permissions::allow_all(), None, Vec::new()).unwrap();
        match runtime.eval_value(script, "@surface").await.unwrap() {
            mlua::Value::String(s) => s.to_str().unwrap().to_string(),
            other => panic!("surface script returned {other:?}"),
        }
    })
}

/// `"ob:name" =>` entries of the module loader: the list cannot drift from the code.
fn module_names() -> Vec<String> {
    let src = fs::read_to_string(root().join("src/runtime/stdlib/mod.rs")).unwrap();
    let mut names = BTreeSet::new();
    for line in src.lines() {
        let t = line.trim_start();
        if let Some(rest) = t.strip_prefix("\"ob:")
            && let Some(end) = rest.find('"')
            && rest[end..].contains("=>")
        {
            names.insert(format!("ob:{}", &rest[..end]));
        }
    }
    assert!(names.len() > 20, "found only {} modules", names.len());
    names.into_iter().collect()
}

fn modules_section() -> Vec<String> {
    let list = module_names()
        .iter()
        .map(|n| format!("\"{n}\""))
        .collect::<Vec<_>>()
        .join(",");
    let out = run_lua(&format!(
        r#"
        local lines = {{}}
        local function sorted(t)
            local k = {{}}
            -- A name that starts with `_` is private by convention: not part of the surface.
            for n in pairs(t) do
                if tostring(n):sub(1, 1) ~= "_" then k[#k + 1] = tostring(n) end
            end
            table.sort(k)
            return k
        end
        for _, name in ipairs({{ {list} }}) do
            local ok, m = pcall(require, name)
            if not ok then
                lines[#lines + 1] = name .. " <unavailable>"
            elseif type(m) == "table" then
                lines[#lines + 1] = name
                for _, k in ipairs(sorted(m)) do
                    local v = m[k]
                    lines[#lines + 1] = name .. "." .. k .. " " .. type(v)
                    if type(v) == "table" then
                        for _, k2 in ipairs(sorted(v)) do
                            lines[#lines + 1] = name .. "." .. k .. "." .. k2 .. " " .. type(v[k2])
                        end
                    end
                end
            end
        end
        return table.concat(lines, "\n")
    "#
    ));
    out.lines().map(str::to_string).collect()
}

fn ctx_section() -> Vec<String> {
    let out = run_lua(
        r#"
        local router = require("ob:router")
        local seen = {}
        local app = router.new():get("/x", function(ctx)
            local mt = getmetatable(ctx)
            for k in pairs(mt.__index) do seen[#seen + 1] = "ctx:" .. tostring(k) end
            return ctx:text("ok")
        end)
        app:handle({ method = "GET", path = "/x", headers = {}, query = {} })
        table.sort(seen)
        return table.concat(seen, "\n")
    "#,
    );
    out.lines().map(str::to_string).collect()
}

/// The keys of a problem+json document (RFC 7807): the standard members plus `code`, which
/// `ctx:problem` and the framework errors add. Extension members are the application's.
fn problem_section() -> Vec<String> {
    let out = run_lua(
        r#"
        local router = require("ob:router")
        local json = require("ob:json")
        local app = router.new():get("/api/x", function(ctx)
            return ctx:problem(422, "bad", { code = "validation_failed" })
        end)
        local res = app:handle({ method = "GET", path = "/api/x", query = {}, headers = {}, remote_addr = "10.1.1.1" })
        local doc = json.decode(res.body)
        local seen = {}
        for k, v in pairs(doc) do seen[#seen + 1] = "problem." .. tostring(k) .. " " .. type(v) end
        table.sort(seen)
        return "content-type " .. tostring(res.headers["Content-Type"]) .. "\n" .. table.concat(seen, "\n")
    "#,
    );
    out.lines().map(str::to_string).collect()
}

fn config_section() -> Vec<String> {
    let mut lines = Vec::new();
    for (section, keys) in orbita::config_check::schema() {
        for k in keys {
            lines.push(format!("{section}.{k}"));
        }
    }
    lines.sort();
    lines
}

fn help(args: &[&str]) -> String {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_ob"))
        .args(args)
        .arg("--help")
        .output()
        .expect("run ob --help");
    String::from_utf8_lossy(&out.stdout).to_string()
}

fn cli_walk(path: &[String], lines: &mut Vec<String>) {
    let args: Vec<&str> = path[1..].iter().map(String::as_str).collect();
    let text = help(&args);
    let mut in_commands = false;
    let mut in_options = false;
    let mut subs = Vec::new();
    for line in text.lines() {
        if line.starts_with("Commands:") {
            in_commands = true;
            in_options = false;
            continue;
        }
        if line.starts_with("Options:") || line.starts_with("Arguments:") {
            in_options = line.starts_with("Options:");
            in_commands = false;
            continue;
        }
        if line.trim().is_empty() {
            in_commands = false;
            in_options = false;
            continue;
        }
        if in_commands {
            if let Some(name) = line.split_whitespace().next()
                && name != "help"
            {
                subs.push(name.to_string());
            }
        } else if in_options {
            for word in line.split_whitespace().take(3) {
                let word = word.trim_end_matches(',');
                if let Some(flag) = word.strip_prefix("--") {
                    let flag = flag.split(['=', '[', '<']).next().unwrap_or(flag);
                    if flag != "help" && flag != "version" {
                        lines.push(format!("{} --{flag}", path.join(" ")));
                    }
                    break;
                }
            }
        }
    }
    for s in subs {
        let mut next = path.to_vec();
        next.push(s);
        lines.push(next.join(" "));
        cli_walk(&next, lines);
    }
}

/// The rule names `ctx:validate` reports: the keys of `[validation]` in the built-in English catalogue.
fn validation_section() -> Vec<String> {
    let text = fs::read_to_string(root().join("templates/locales/en.toml")).unwrap();
    let doc: toml::Value = toml::from_str(&text).unwrap();
    let mut rules: Vec<String> = doc["validation"]
        .as_table()
        .unwrap()
        .iter()
        .filter(|(_, v)| v.is_str())
        .map(|(k, _)| k.clone())
        .collect();
    rules.sort();
    rules
}

/// Every rule has a message in each language the project ships.
#[test]
fn every_rule_has_a_message_in_each_shipped_language() {
    for file in ["en", "pt-BR"] {
        let text =
            fs::read_to_string(root().join(format!("templates/locales/{file}.toml"))).unwrap();
        let doc: toml::Value = toml::from_str(&text).unwrap();
        for rule in validation_section() {
            assert!(
                doc["validation"]
                    .get(&rule)
                    .is_some_and(toml::Value::is_str),
                "{file}.toml has no validation.{rule}"
            );
        }
    }
}

fn cli_section() -> Vec<String> {
    let mut lines = Vec::new();
    cli_walk(&["ob".to_string()], &mut lines);
    lines.sort();
    lines.dedup();
    lines
}

const HEADER: &str = "# Frozen surface. Regenerate with: UPDATE_SURFACE=1 cargo test --test surface\n\
# Sections [modules] [ctx] [problem] [validation] [config] [cli] are generated; [userdata] is maintained by hand.\n\
# A module member whose name starts with `_` is private and is not listed.\n";

fn split_sections(text: &str) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for line in text.lines() {
        if line.starts_with('#') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            out.push((name.to_string(), Vec::new()));
        } else if !line.trim().is_empty()
            && let Some((_, v)) = out.last_mut()
        {
            v.push(line.to_string());
        }
    }
    out
}

fn section<'a>(all: &'a [(String, Vec<String>)], name: &str) -> &'a [String] {
    all.iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_slice())
        .unwrap_or(&[])
}

fn render(generated: &[(&str, Vec<String>)], userdata: &[String]) -> String {
    let mut s = String::from(HEADER);
    for (name, lines) in generated {
        s.push_str(&format!("\n[{name}]\n"));
        for l in lines {
            s.push_str(l);
            s.push('\n');
        }
    }
    s.push_str("\n[userdata]\n");
    for l in userdata {
        s.push_str(l);
        s.push('\n');
    }
    s
}

#[test]
fn the_public_surface_matches_the_snapshot() {
    let generated = vec![
        ("modules", modules_section()),
        ("ctx", ctx_section()),
        ("problem", problem_section()),
        ("validation", validation_section()),
        ("config", config_section()),
        ("cli", cli_section()),
    ];
    let existing = fs::read_to_string(snapshot_path()).unwrap_or_default();
    let parsed = split_sections(&existing);
    let userdata: Vec<String> = section(&parsed, "userdata").to_vec();

    if std::env::var("UPDATE_SURFACE").is_ok() {
        fs::write(snapshot_path(), render(&generated, &userdata)).unwrap();
        return;
    }

    let mut problems = Vec::new();
    for (name, now) in &generated {
        let before: BTreeSet<&String> = section(&parsed, name).iter().collect();
        let after: BTreeSet<&String> = now.iter().collect();
        for gone in before.difference(&after) {
            problems.push(format!("[{name}] REMOVED (breaking): {gone}"));
        }
        for new in after.difference(&before) {
            problems.push(format!("[{name}] ADDED: {new}"));
        }
    }
    assert!(
        problems.is_empty(),
        "\nThe public surface changed:\n  {}\n\nIf this is intentional, run\n  \
         UPDATE_SURFACE=1 cargo test --test surface\nreview the diff of tests/snapshots/surface.txt \
         and describe it in CHANGELOG.md. Removing or renaming something needs a deprecation first.\n",
        problems.join("\n  ")
    );
}

/// Every method listed under `[userdata]` still exists on the object it belongs to.
#[test]
fn objects_keep_the_methods_the_snapshot_lists() {
    let parsed = split_sections(&fs::read_to_string(snapshot_path()).unwrap_or_default());
    let listed = section(&parsed, "userdata");
    assert!(!listed.is_empty(), "the [userdata] section is empty");
    let pairs: Vec<String> = listed
        .iter()
        .map(|l| {
            let (obj, method) = l.split_once(':').expect("lines are object:method");
            format!("{{\"{obj}\",\"{method}\"}}")
        })
        .collect();
    let out = run_lua(&format!(
        r#"
        local db = require("ob:db")
        local conn = db.connect(":memory:")
        local T = conn:table("surface_t", {{ id = db.integer():primary_key():auto_increment(), n = db.text() }})
        local objects = {{
            conn = conn,
            table = T,
            query = T:select(),
            update = T:update({{ n = "x" }}),
            delete = T:delete(),
            column = db.integer(),
            router = require("ob:router").new(),
        }}
        local missing = {{}}
        for _, pair in ipairs({{ {} }}) do
            local obj, method = pair[1], pair[2]
            local ok, v = pcall(function() return objects[obj][method] end)
            if not (ok and v ~= nil) then missing[#missing + 1] = obj .. ":" .. method end
        end
        return table.concat(missing, "\n")
    "#,
        pairs.join(",")
    ));
    assert!(
        out.is_empty(),
        "these methods are listed in surface.txt but no longer exist (breaking):\n{out}"
    );
}
