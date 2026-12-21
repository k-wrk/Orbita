//! End-to-end tests of the `ob` binary: scaffolds, generators, migrations, custom commands and
//! module resolution. Each test works in its own temporary project directory.

use std::path::PathBuf;
use std::process::{Command, Output};

struct Project {
    dir: PathBuf,
}

impl Project {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("ob-cli-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Project { dir }
    }

    fn ob(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_ob"))
            .args(args)
            .current_dir(&self.dir)
            .env("NO_COLOR", "1")
            // The commands that change a database ask first; a test run has no terminal and no one to ask.
            .env("CI", "1")
            .output()
            .expect("failed to run ob")
    }

    /// Runs `ob` and asserts a zero exit status; returns stdout + stderr without ANSI colors.
    fn ok(&self, args: &[&str]) -> String {
        let out = self.ob(args);
        let text = plain(&out);
        assert!(
            out.status.success(),
            "`ob {}` failed ({:?}):\n{text}",
            args.join(" "),
            out.status.code()
        );
        text
    }

    fn write(&self, rel: &str, content: &str) {
        let path = self.dir.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    fn exists(&self, rel: &str) -> bool {
        self.dir.join(rel).exists()
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn plain(out: &Output) -> String {
    let mut s = String::from_utf8_lossy(&out.stdout).into_owned();
    s.push_str(&String::from_utf8_lossy(&out.stderr));
    // Strip ANSI escapes.
    let mut clean = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            for n in chars.by_ref() {
                if n.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            clean.push(c);
        }
    }
    clean
}

fn assert_files(p: &Project, files: &[&str]) {
    for f in files {
        assert!(
            p.exists(f),
            "expected '{f}' to exist in {}",
            p.dir.display()
        );
    }
}

/// A freshly generated project must pass its own checks: lint and format.
fn assert_self_consistent(p: &Project) {
    p.ok(&["lint"]);
    p.ok(&["fmt", "--check"]);
}

#[test]
fn version_and_help() {
    let p = Project::new("version");
    assert!(p.ok(&["--version"]).contains(env!("CARGO_PKG_VERSION")));
    assert!(p.ok(&["--help"]).contains("generate"));
}

#[test]
fn eval_prints_and_reports_errors_with_a_failing_status() {
    let p = Project::new("eval");
    assert_eq!(p.ok(&["eval", "print(1 + 1)"]).trim(), "2");
    let out = p.ob(&["eval", "error('boom')"]);
    assert!(!out.status.success());
    assert!(plain(&out).contains("boom"));
}

#[test]
fn running_a_missing_file_fails() {
    let p = Project::new("missing");
    assert!(!p.ob(&["run", "nope.tyl"]).status.success());
}

#[test]
fn api_scaffold_passes_its_own_tests_lint_and_format() {
    let p = Project::new("api");
    p.ok(&["init", "--api"]);
    assert_files(
        &p,
        &[
            "ob.toml",
            "config.toml",
            "DEPLOY.md",
            "src/main.tyl",
            "src/app.tyl",
            "src/apps/items/routes.tyl",
        ],
    );
    let tests = p.ok(&["test"]);
    assert!(tests.contains("5 passed, 0 failed"), "{tests}");
    assert_self_consistent(&p);
}

#[test]
fn cli_scaffold_passes_its_own_tests_lint_and_format() {
    let p = Project::new("cli");
    p.ok(&["init", "--cli"]);
    assert!(p.ok(&["test"]).contains("1 passed, 0 failed"));
    assert_self_consistent(&p);
}

#[test]
fn web_scaffold_is_lint_and_format_clean() {
    let p = Project::new("web");
    p.ok(&["init", "--web"]);
    assert_files(&p, &["ob.toml", "config.toml", "src/main.tyl"]);
    assert_self_consistent(&p);
}

#[test]
fn init_refuses_to_overwrite_an_existing_project() {
    let p = Project::new("reinit");
    p.ok(&["init", "--api"]);
    p.write("src/main.tyl", "-- mine\n");
    let _ = p.ob(&["init", "--api"]);
    assert_eq!(
        std::fs::read_to_string(p.dir.join("src/main.tyl")).unwrap(),
        "-- mine\n",
        "re-running init overwrote user code"
    );
}

#[test]
fn generators_create_files_that_lint_and_format_cleanly() {
    let p = Project::new("generate");
    p.ok(&["init", "--web"]);
    p.ok(&["generate", "app", "blog"]);
    p.ok(&["generate", "route", "blog/posts/index"]);
    p.ok(&["generate", "component", "blog/card"]);
    p.ok(&["generate", "auth"]);
    assert_files(
        &p,
        &[
            "src/apps/blog/blog_test.tyl",
            "src/apps/blog/routes/posts/index.tyl",
            "src/apps/blog/routes/posts/index.html",
            "src/apps/blog/components/card/card.tyl",
            "src/apps/blog/components/card/card.html",
            "src/apps/blog/components/card/card.css",
            "src/apps/auth/routes/register.tyl",
        ],
    );
    assert_self_consistent(&p);
    assert!(p.ok(&["test"]).contains("0 failed"));
}

#[test]
fn migrations_apply_once_and_show_in_status() {
    let p = Project::new("migrate");
    p.ok(&["init", "--web"]);
    assert!(p.ok(&["db", "status"]).contains("No migrations"));
    p.ok(&["generate", "migration", "create_posts"]);
    assert!(p.exists("migrations/001_create_posts.sql"));
    assert!(p.ok(&["db", "migrate"]).contains("001_create_posts.sql"));
    let status = p.ok(&["db", "status"]);
    assert!(
        status.contains("applied") && status.contains("001_create_posts.sql"),
        "{status}"
    );
    // A second run has nothing left to apply.
    assert!(!p.ok(&["db", "migrate"]).contains("[OK]"));
}

#[test]
fn custom_commands_are_listed_and_run() {
    let p = Project::new("cmd");
    p.ok(&["init", "--web"]);
    assert!(p.ok(&["cmd"]).contains("No custom commands"));
    p.ok(&["generate", "command", "hello"]);
    assert!(p.ok(&["cmd"]).contains("ob cmd hello"));
    assert!(p.ok(&["cmd", "hello"]).contains("executed successfully"));
    assert!(!p.ob(&["cmd", "does-not-exist"]).status.success());
}

#[test]
fn relative_requires_resolve_against_the_calling_file() {
    let p = Project::new("require");
    p.write(
        "ob.toml",
        "[package]\nname = \"req\"\nversion = \"0.1.0\"\n",
    );
    // Two different modules with the same relative name, in different directories.
    p.write("src/a/model.lua", "return { who = 'a' }\n");
    p.write("src/b/model.lua", "return { who = 'b' }\n");
    p.write("src/a/use.lua", "return require('./model').who\n");
    p.write("src/b/use.lua", "return require('./model').who\n");
    p.write(
        "src/shared/fmt.lua",
        "return function(s) return '<' .. s .. '>' end\n",
    );
    p.write(
        "src/a/deep/up.lua",
        "return require('../../shared/fmt')('x')\n",
    );
    p.write(
        "src/main.lua",
        "local a = require('./a/use')\nlocal b = require('./b/use')\nprint(a .. b .. require('./a/deep/up'))\n",
    );
    assert_eq!(p.ok(&["run", "src/main.lua"]).trim(), "ab<x>");
}

#[test]
fn a_relative_require_cannot_escape_the_project() {
    let p = Project::new("escape");
    p.write(
        "ob.toml",
        "[package]\nname = \"esc\"\nversion = \"0.1.0\"\n",
    );
    let outside = p
        .dir
        .parent()
        .unwrap()
        .join(format!("ob-secret-{}.lua", std::process::id()));
    std::fs::write(&outside, "return 'leaked'\n").unwrap();
    p.write(
        "src/main.lua",
        &format!(
            "local ok = pcall(require, '../../{}')\nprint(ok)\n",
            outside.file_stem().unwrap().to_string_lossy()
        ),
    );
    let out = p.ok(&["run", "src/main.lua"]);
    let _ = std::fs::remove_file(&outside);
    assert_eq!(
        out.trim(),
        "false",
        "a relative require reached outside the project"
    );
}

#[test]
fn routes_lists_the_table_without_starting_the_server() {
    let p = Project::new("routes");
    p.ok(&["init", "--api"]);
    let table = p.ok(&["routes"]);
    assert!(table.starts_with("METHOD"), "{table}");
    for want in ["/api/health", "/api/v1/items/:id", "POST"] {
        assert!(table.contains(want), "missing {want} in:\n{table}");
    }
    let json: serde_json::Value = serde_json::from_str(&p.ok(&["routes", "--json"])).unwrap();
    let rows = json.as_array().unwrap();
    assert!(
        rows.iter()
            .any(|r| r["method"] == "GET" && r["path"] == "/api/health")
    );
    assert!(rows.iter().all(|r| r["kind"].is_string()));
}

#[test]
fn routes_shows_file_routes_and_static_mounts() {
    let p = Project::new("routes-web");
    p.ok(&["init", "--web"]);
    let table = p.ok(&["routes"]);
    assert!(
        table.contains("file") && table.contains("routes/index.tyl"),
        "{table}"
    );
    assert!(table.contains("static"), "{table}");
}

#[test]
fn routes_fails_clearly_without_an_entry_point() {
    let p = Project::new("routes-none");
    let out = p.ob(&["routes"]);
    assert!(!out.status.success());
    assert!(plain(&out).contains("no entry point"));
    assert!(!p.ob(&["routes", "missing.tyl"]).status.success());
}

#[test]
fn doctor_passes_on_a_fresh_scaffold() {
    let p = Project::new("doctor-ok");
    p.ok(&["init", "--api"]);
    let report = p.ok(&["doctor"]);
    assert!(report.contains("[ok  ] ob.toml"), "{report}");
    assert!(report.contains("0 failed"), "{report}");
    let json: serde_json::Value = serde_json::from_str(&p.ok(&["doctor", "--json"])).unwrap();
    assert!(
        json.as_array()
            .unwrap()
            .iter()
            .all(|c| c["status"] != "fail")
    );
}

#[test]
fn doctor_fails_on_a_broken_project() {
    let p = Project::new("doctor-bad");
    // No ob.toml at all.
    let out = p.ob(&["doctor"]);
    assert!(!out.status.success());
    assert!(plain(&out).contains("[FAIL] ob.toml"));

    // A config file that does not parse.
    let q = Project::new("doctor-badcfg");
    q.ok(&["init", "--api"]);
    q.write("config.toml", "[server\n");
    let out = q.ob(&["doctor"]);
    assert!(!out.status.success());
    assert!(plain(&out).contains("config.toml"));
}

#[test]
fn doctor_requires_a_secret_in_production_and_strict_fails_on_warnings() {
    let p = Project::new("doctor-prod");
    p.ok(&["init", "--api"]);
    let out = Command::new(env!("CARGO_BIN_EXE_ob"))
        .arg("doctor")
        .current_dir(&p.dir)
        .env("APP_ENV", "production")
        .env_remove("APP_SECRET")
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(plain(&out).contains("APP_SECRET"));

    // With a secret only warnings remain (http url, log mailer, SQLite): fine, unless --strict.
    let run = |strict: bool| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_ob"));
        c.arg("doctor")
            .current_dir(&p.dir)
            .env("APP_ENV", "production")
            .env("APP_SECRET", "x".repeat(40));
        if strict {
            c.arg("--strict");
        }
        c.output().unwrap()
    };
    assert!(run(false).status.success());
    assert!(!run(true).status.success());
}

#[test]
fn generate_model_writes_model_migration_and_a_passing_test() {
    let p = Project::new("model");
    p.ok(&["init", "--api"]);
    let out = p.ok(&[
        "g",
        "model",
        "BlogPost",
        "title:string:required",
        "views:integer",
        "price:real",
    ]);
    assert!(
        out.contains("src/models/blog_post.tyl") && out.contains("001_create_blog_posts.sql"),
        "{out}"
    );
    let sql = std::fs::read_to_string(p.dir.join("migrations/001_create_blog_posts.sql")).unwrap();
    assert!(
        sql.contains("title TEXT NOT NULL") && sql.contains("DROP TABLE IF EXISTS blog_posts"),
        "{sql}"
    );

    assert!(
        p.ok(&["db", "migrate"])
            .contains("001_create_blog_posts.sql")
    );
    assert!(p.ok(&["test"]).contains("0 failed"));
    assert_self_consistent(&p);
    assert!(p.ok(&["db", "rollback"]).contains("DOWN"));
}

#[test]
fn generate_model_rejects_bad_input_and_never_overwrites() {
    let p = Project::new("model-bad");
    p.ok(&["init", "--api"]);
    for args in [
        vec!["g", "model", "Post", "title"],
        vec!["g", "model", "Post", "title:nope"],
        vec!["g", "model", "Post", "id:integer"],
        vec!["g", "model", "Post", "a:string", "a:integer"],
        vec!["g", "model", "9bad"],
    ] {
        assert!(!p.ob(&args).status.success(), "{args:?} should fail");
    }
    assert!(
        !p.exists("src/models"),
        "a rejected model left files behind"
    );
    p.ok(&["g", "model", "Post", "title:string"]);
    p.write("src/models/post.tyl", "-- mine\n");
    assert!(
        !p.ob(&["g", "model", "Post", "title:string"])
            .status
            .success()
    );
    assert_eq!(
        std::fs::read_to_string(p.dir.join("src/models/post.tyl")).unwrap(),
        "-- mine\n"
    );
}

#[test]
fn web_and_api_scaffolds_ship_the_project_kit() {
    for (kind, name) in [("--web", "kit-web"), ("--api", "kit-api")] {
        let p = Project::new(name);
        p.ok(&["init", kind]);
        assert_files(
            &p,
            &[
                "justfile",
                "infra/dev.sh",
                "config.dev.toml",
                "docs/decisions.md",
                "README.md",
            ],
        );
        for skill in [
            "writing-orbita-apps",
            "writing-orbita-db",
            "building-orbita-ui",
            "testing-orbita",
            "deploying-orbita",
        ] {
            assert_files(&p, &[&format!(".agents/skills/{skill}/SKILL.md")]);
        }
        let readme = std::fs::read_to_string(p.dir.join("README.md")).unwrap();
        for section in [
            "## Run locally",
            "## Tests",
            "## Configuration",
            "## Structure",
        ] {
            assert!(readme.contains(section), "{kind}: README lacks '{section}'");
        }
        let just = std::fs::read_to_string(p.dir.join("justfile")).unwrap();
        for recipe in ["doctor:", "up:", "test:", "services:", "down:"] {
            assert!(just.contains(recipe), "{kind}: justfile lacks '{recipe}'");
        }
        let dev = std::fs::read_to_string(p.dir.join("infra/dev.sh")).unwrap();
        assert!(dev.contains("5433") && dev.contains("APP_ENV=dev"), "{dev}");
        assert!(
            dev.contains("docker compose up -d --wait postgres"),
            "{dev}"
        );
        let compose = std::fs::read_to_string(p.dir.join("docker-compose.yml")).unwrap();
        for svc in ["postgres:", "redis:", "mongo:", "healthcheck:"] {
            assert!(compose.contains(svc), "{kind}: compose lacks '{svc}'");
        }
        assert!(!dev.contains("__NAME__") && !dev.contains("__DB__"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(p.dir.join("infra/dev.sh"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o111, 0o111, "infra/dev.sh is not executable");
        }
        // The dev profile is a valid config and the project is still healthy and clean.
        p.ok(&["doctor"]);
        assert_self_consistent(&p);
    }
}

#[test]
fn the_web_scaffold_may_reach_the_dev_postgres_port() {
    let p = Project::new("kit-perms");
    p.ok(&["init", "--web"]);
    let manifest = std::fs::read_to_string(p.dir.join("ob.toml")).unwrap();
    // RT-04: fresh scaffolds omit `[permissions].net` and derive hosts from config.
    assert!(
        !manifest.contains("net   =") && !manifest.contains("net ="),
        "{manifest}"
    );
    let out = Command::new(env!("CARGO_BIN_EXE_ob"))
        .current_dir(&p.dir)
        .env("NO_COLOR", "1")
        // The commands that change a database ask first; a test run has no terminal and no one to ask.
        .env("CI", "1")
        .env("APP_ENV", "dev")
        .env(
            "DATABASE_URL",
            "postgres://orbita:orbita@127.0.0.1:5433/orbita",
        )
        .arg("doctor")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("127.0.0.1:5433"),
        "expected derived dev postgres port in doctor output:\n{stdout}"
    );
}

/// A project with one model, no migrations and an empty SQLite database.
fn model_project(name: &str) -> Project {
    let p = Project::new(name);
    p.ok(&["init", "--api"]);
    p
}

fn replace_in(p: &Project, rel: &str, from: &str, to: &str) {
    let path = p.dir.join(rel);
    let s = std::fs::read_to_string(&path).unwrap();
    assert!(s.contains(from), "{rel} lacks {from:?}");
    std::fs::write(path, s.replace(from, to)).unwrap();
}

#[test]
fn migrate_generate_writes_create_table_for_a_new_model_and_applies_nothing() {
    let p = model_project("gen-create");
    let out = p.ok(&["db", "migrate", "--generate"]);
    assert!(out.contains("001_schema_sync.sql"), "{out}");
    let sql = std::fs::read_to_string(p.dir.join("migrations/001_schema_sync.sql")).unwrap();
    assert!(sql.contains("CREATE TABLE IF NOT EXISTS items ("), "{sql}");
    assert!(sql.contains("name TEXT NOT NULL"), "{sql}");
    assert!(
        sql.contains("-- +migrate Down\nDROP TABLE IF EXISTS items;"),
        "{sql}"
    );
    // Generating loads the models but must not create their tables.
    assert!(
        p.ok(&["db", "status"])
            .contains("[pending] 001_schema_sync.sql")
    );
    // Applying it brings the database in sync with the model.
    p.ok(&["db", "migrate"]);
    let again = p.ok(&["db", "migrate", "--generate"]);
    assert!(again.contains("nothing to generate"), "{again}");
    assert!(!p.exists("migrations/002_schema_sync.sql"));
}

#[test]
fn migrate_generate_adds_new_columns_and_reports_the_unsafe_ones() {
    let p = model_project("gen-columns");
    p.ok(&["db", "migrate", "--generate"]);
    p.ok(&["db", "migrate"]);
    replace_in(
        &p,
        "src/apps/items/model.tyl",
        "    created_at =",
        "    stock = db.integer():default(0),\n    sku = db.text():not_null(),\n    slug = db.text():unique(),\n    created_at =",
    );
    let out = p.ok(&["db", "migrate", "--generate", "--name", "add_stock"]);
    assert!(out.contains("002_add_stock.sql"), "{out}");
    assert!(
        out.contains("items.sku") && out.contains("NOT NULL"),
        "{out}"
    );
    assert!(
        out.contains("items.slug") && out.contains("UNIQUE"),
        "{out}"
    );
    let sql = std::fs::read_to_string(p.dir.join("migrations/002_add_stock.sql")).unwrap();
    assert!(
        sql.contains("ALTER TABLE items ADD COLUMN stock INTEGER DEFAULT 0;"),
        "{sql}"
    );
    assert!(!sql.contains("sku") && !sql.contains("slug"), "{sql}");
    assert!(
        sql.contains("ALTER TABLE items DROP COLUMN stock;"),
        "{sql}"
    );
    // The generated migration really runs, and rolls back.
    p.ok(&["db", "migrate"]);
    p.ok(&["db", "rollback"]);
}

#[test]
fn migrate_generate_refuses_pending_migrations_and_projects_without_models() {
    let p = model_project("gen-guards");
    p.ok(&["db", "migrate", "--generate"]);
    let out = p.ob(&["db", "migrate", "--generate"]);
    assert!(!out.status.success());
    assert!(plain(&out).contains("still pending"), "{}", plain(&out));

    let empty = Project::new("gen-empty");
    empty.write("src/main.tyl", "print('hi')\n");
    let out = empty.ob(&["db", "migrate", "--generate"]);
    assert!(!out.status.success());
    assert!(plain(&out).contains("no models found"), "{}", plain(&out));
}

#[test]
fn migrate_generate_picks_up_models_from_ob_g_model() {
    let p = model_project("gen-gmodel");
    p.ok(&["g", "model", "Post", "title:string:required"]);
    p.ok(&["db", "migrate"]);
    // `ob g model` wrote its own migration; the generated diff finds nothing left to do for it,
    // but the scaffold's `items` table is new.
    let out = p.ok(&["db", "migrate", "--generate"]);
    assert!(out.contains("002_schema_sync.sql"), "{out}");
    let sql = std::fs::read_to_string(p.dir.join("migrations/002_schema_sync.sql")).unwrap();
    assert!(sql.contains("CREATE TABLE IF NOT EXISTS items"), "{sql}");
    assert!(!sql.contains("posts"), "{sql}");
}

const COUNTING_SEED: &str = r#"local fs = require("ob:fs")
local n = 0
if fs.exists("seed_count.txt") then n = tonumber(fs.read_file("seed_count.txt")) end
fs.write_file("seed_count.txt", tostring(n + 1))
"#;

fn add_notes_migration(p: &Project, name: &str, table: &str) {
    let out = p.ok(&["g", "migration", name]);
    let file = out
        .split_whitespace()
        .find(|w| w.ends_with(&format!("{name}.sql")))
        .unwrap_or_else(|| panic!("no migration path in: {out}"))
        .to_string();
    let path = if std::path::Path::new(&file).is_absolute() {
        PathBuf::from(&file)
    } else {
        p.dir.join(&file)
    };
    std::fs::write(
        path,
        format!(
            "-- +migrate Up\nCREATE TABLE {table} (id INTEGER PRIMARY KEY, title TEXT);\n\n-- +migrate Down\nDROP TABLE {table};\n"
        ),
    )
    .unwrap();
}

fn seed_count(p: &Project) -> Option<u32> {
    std::fs::read_to_string(p.dir.join("seed_count.txt"))
        .ok()
        .map(|s| s.trim().parse().unwrap())
}

#[test]
fn db_prepare_migrates_seeds_a_fresh_database_once_and_is_idempotent() {
    let p = Project::new("prepare");
    p.ok(&["init", "--api"]);
    p.write("seeds/seed.tyl", COUNTING_SEED);
    add_notes_migration(&p, "create_notes", "notes");

    let first = p.ok(&["db", "prepare"]);
    assert!(
        first.contains("applied 1") && first.contains("Seed: ran"),
        "{first}"
    );
    assert!(first.contains("Database is ready."), "{first}");
    assert_eq!(seed_count(&p), Some(1));
    assert!(
        p.ok(&["db", "status"])
            .contains("[applied] 001_create_notes.sql")
    );

    let again = p.ok(&["db", "prepare"]);
    assert!(
        again.contains("up to date") && again.contains("already initialised"),
        "{again}"
    );
    assert_eq!(
        seed_count(&p),
        Some(1),
        "an initialised database must not be reseeded"
    );

    // A later migration is applied, but the data is not reseeded.
    add_notes_migration(&p, "create_tags", "tags");
    let third = p.ok(&["db", "prepare"]);
    assert!(third.contains("applied 1"), "{third}");
    assert_eq!(seed_count(&p), Some(1));
}

#[test]
fn db_prepare_without_a_seed_script_or_with_no_seed_skips_seeding() {
    let none = Project::new("prepare-noseed-file");
    none.ok(&["init", "--api"]);
    add_notes_migration(&none, "create_notes", "notes");
    assert!(none.ok(&["db", "prepare"]).contains("no seed script"));

    let flagged = Project::new("prepare-flag");
    flagged.ok(&["init", "--api"]);
    flagged.write("seeds/seed.tyl", COUNTING_SEED);
    add_notes_migration(&flagged, "create_notes", "notes");
    assert!(
        flagged
            .ok(&["db", "prepare", "--no-seed"])
            .contains("--no-seed")
    );
    assert_eq!(seed_count(&flagged), None);
}

fn run_with_env(p: &Project, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ob"));
    cmd.args(args)
        .current_dir(&p.dir)
        .env("NO_COLOR", "1")
        // The commands that change a database ask first; a test run has no terminal and no one to ask.
        .env("CI", "1");
    for (k, v) in env {
        cmd.env(k, v);
    }
    cmd.output().expect("failed to run ob")
}

const SHORT_SECRET: &str = "too-short";

fn prod_env(secret: &str) -> Vec<(&str, &str)> {
    vec![("APP_ENV", "production"), ("APP_SECRET", secret)]
}

#[test]
fn production_checks_the_secret_when_ob_auth_is_loaded() {
    let p = Project::new("secret-auth");
    p.write(
        "uses_auth.tyl",
        "local auth = require('ob:auth')\nprint('loaded')\n",
    );
    p.write("no_auth.tyl", "print('no auth here')\n");

    // Loading ob:auth with a short secret in production fails, and says how to fix it.
    let out = run_with_env(&p, &["run", "uses_auth.tyl", "-A"], &prod_env(SHORT_SECRET));
    let text = plain(&out);
    assert!(!out.status.success(), "{text}");
    assert!(text.contains("shorter than 32 characters"), "{text}");
    assert!(text.contains("openssl rand -hex 32"), "{text}");

    // Missing entirely: the message says it is not set.
    let out = run_with_env(&p, &["run", "uses_auth.tyl", "-A"], &prod_env(""));
    assert!(plain(&out).contains("is not set"), "{}", plain(&out));

    // A long secret loads.
    let long = "s".repeat(40);
    let out = run_with_env(&p, &["run", "uses_auth.tyl", "-A"], &prod_env(&long));
    assert!(out.status.success(), "{}", plain(&out));

    // An app that never loads ob:auth needs no secret.
    let out = run_with_env(&p, &["run", "no_auth.tyl", "-A"], &prod_env(""));
    assert!(out.status.success(), "{}", plain(&out));

    // Development is never blocked: it generates its own secret.
    let out = run_with_env(
        &p,
        &["run", "uses_auth.tyl", "-A"],
        &[("APP_ENV", "development")],
    );
    assert!(out.status.success(), "{}", plain(&out));
}

#[test]
fn doctor_requires_the_secret_only_for_apps_that_use_ob_auth() {
    let p = Project::new("secret-doctor");
    p.ok(&["init", "--cli"]);
    let proj = &p;

    let out = run_with_env(proj, &["doctor"], &prod_env(""));
    let text = plain(&out);
    assert!(
        text.contains("not applicable: no source loads ob:auth"),
        "{text}"
    );

    proj.write("src/login.tyl", "local auth = require('ob:auth')\n");
    let out = run_with_env(proj, &["doctor"], &prod_env(SHORT_SECRET));
    let text = plain(&out);
    assert!(text.contains("shorter than 32 characters"), "{text}");
    assert!(!out.status.success(), "{text}");
}

const VALIDATE_APP: &str = r#"
local router = require("ob:router")
local app = router.new():post("/check", function(ctx)
    local data, errors = ctx:validate({ name = "required|min:3", age = "integer", kind = "in:a,b", mail = "email" })
    if errors then
        return ctx:json(errors, 422)
    end
    return ctx:json({ ok = true })
end)
local res = app:handle({
    method = "POST",
    path = "/check",
    headers = { ["content-type"] = "application/json" },
    body = '{"name":"ab","age":"x","kind":"z","mail":"nope"}',
})
print(res.body)
local empty = app:handle({
    method = "POST",
    path = "/check",
    headers = { ["content-type"] = "application/json" },
    body = '{}',
})
print(empty.body)
"#;

fn validation_output(p: &Project) -> String {
    let out = p.ob(&["run", "check.tyl", "-A"]);
    assert!(out.status.success(), "{}", plain(&out));
    plain(&out)
}

#[test]
fn validation_messages_are_english_and_follow_the_configured_locale() {
    let p = Project::new("l10n");
    p.write("check.tyl", VALIDATE_APP);

    // Default: English, whatever the project contains.
    let text = validation_output(&p);
    assert!(
        text.contains("The name field must be at least 3 characters."),
        "{text}"
    );
    assert!(text.contains("The age field must be an integer."), "{text}");
    assert!(
        text.contains("The kind field must be one of: a, b."),
        "{text}"
    );
    assert!(
        text.contains("The mail field must be a valid email address."),
        "{text}"
    );
    assert!(text.contains("The name field is required."), "{text}");

    // `ob g locale pt-BR` publishes the Portuguese texts of 0.9.0; `locale` selects them.
    let out = p.ok(&["g", "locale", "pt-BR"]);
    assert!(
        out.replace('\\', "/").contains("locales/pt-BR.toml"),
        "{out}"
    ); // Windows prints a backslash
    assert!(p.dir.join("locales/pt-BR.toml").is_file());
    // Published but not selected yet: still English.
    assert!(validation_output(&p).contains("The name field is required."));
    p.write("config.toml", "[app]\nlocale = \"pt-BR\"\n");
    let text = validation_output(&p);
    assert!(
        text.contains("O campo 'name' deve ter no mínimo 3 caracteres"),
        "{text}"
    );
    assert!(
        text.contains("O campo 'kind' deve ser um de: a, b"),
        "{text}"
    );
    assert!(text.contains("O campo 'name' é obrigatório"), "{text}");

    // The app owns the file: one key changed, the others fall back to English.
    p.write(
        "locales/pt-BR.toml",
        "[validation]\nrequired = \"Informe :field.\"\n",
    );
    let text = validation_output(&p);
    assert!(text.contains("Informe name."), "{text}");
    assert!(text.contains("The age field must be an integer."), "{text}");

    // A locale with no file at all is English, not blank.
    p.write("config.toml", "[app]\nlocale = \"fr\"\n");
    assert!(validation_output(&p).contains("The name field is required."));
}

#[test]
fn generate_locale_never_overwrites_and_rejects_odd_names() {
    let p = Project::new("l10n-gen");
    p.ok(&["g", "locale", "es"]);
    let es = std::fs::read_to_string(p.dir.join("locales/es.toml")).unwrap();
    assert!(es.contains("TODO: translate"), "{es}");
    assert!(
        es.contains("required = \"The :field field is required.\""),
        "{es}"
    );

    std::fs::write(
        p.dir.join("locales/es.toml"),
        "[validation]\nrequired = \"mine\"\n",
    )
    .unwrap();
    let again = p.ob(&["g", "locale", "es"]);
    assert!(!again.status.success());
    assert!(
        plain(&again).contains("already exists"),
        "{}",
        plain(&again)
    );
    assert!(
        std::fs::read_to_string(p.dir.join("locales/es.toml"))
            .unwrap()
            .contains("mine")
    );

    let bad = p.ob(&["g", "locale", "../etc"]);
    assert!(!bad.status.success());
    assert!(
        plain(&bad).contains("not a language tag"),
        "{}",
        plain(&bad)
    );
}

const REQUEST_ID_APP: &str = r#"
local router = require("ob:router")
local log = require("ob:log")
local app = router.new()
    :get("/who", function(ctx)
        log.info("handling", { path = ctx.path })
        return ctx:json({ id = ctx.request_id })
    end)
    :get("/fail", function(ctx)
        return ctx:problem(409, "taken", { code = "taken" })
    end)
local function call(path, headers)
    headers = headers or {}
    headers.accept = "application/json"
    return app:handle({ method = "GET", path = path, headers = headers })
end
local function header(res, name)
    for k, v in pairs(res.headers or {}) do
        if k:lower() == name:lower() then return v end
    end
end
local json = require("ob:json")
-- 1. a client id is used everywhere
local a = call("/who", { ["x-request-id"] = "client-abc-123", traceparent = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01" })
print("A header=" .. tostring(header(a, "x-request-id")) .. " body=" .. json.decode(a.body).id)
-- 2. no id: one is generated, and it differs per request
local b = call("/who")
local c = call("/who")
print("B generated=" .. tostring(#header(b, "x-request-id") == 26) .. " unique=" .. tostring(header(b, "x-request-id") ~= header(c, "x-request-id")))
-- 3. an unacceptable id is replaced
local d = call("/who", { ["x-request-id"] = "bad id <script>" })
print("D replaced=" .. tostring(header(d, "x-request-id") ~= "bad id <script>" and #header(d, "x-request-id") == 26))
-- 4. problem documents carry it, framework 404s too
local e = call("/fail", { ["x-request-id"] = "id-problem" })
print("E " .. json.decode(e.body).request_id .. " " .. tostring(header(e, "x-request-id")))
local f = call("/nope", { ["x-request-id"] = "id-404" })
print("F " .. f.status .. " " .. json.decode(f.body).request_id)
"#;

#[test]
fn every_request_has_an_id_that_reaches_the_response_the_problem_and_the_logs() {
    let p = Project::new("request-id");
    p.write("rid.tyl", REQUEST_ID_APP);
    let out = run_with_env(&p, &["run", "rid.tyl", "-A"], &[("LOG_FORMAT", "json")]);
    let text = plain(&out);
    assert!(out.status.success(), "{text}");
    assert!(
        text.contains("A header=client-abc-123 body=client-abc-123"),
        "{text}"
    );
    assert!(text.contains("B generated=true unique=true"), "{text}");
    assert!(text.contains("D replaced=true"), "{text}");
    assert!(text.contains("E id-problem id-problem"), "{text}");
    assert!(text.contains("F 404 id-404"), "{text}");
    // The log line written while request A ran carries both ids.
    let line = text
        .lines()
        .find(|l| l.contains("\"msg\":\"handling\"") && l.contains("client-abc-123"))
        .unwrap_or_else(|| panic!("no log line with the request id:\n{text}"));
    assert!(line.contains("\"request_id\":\"client-abc-123\""), "{line}");
    assert!(
        line.contains("\"trace_id\":\"4bf92f3577b34da6a3ce929d0e0e4736\""),
        "{line}"
    );
}

#[test]
fn simultaneous_migrations_apply_each_migration_once() {
    // Two deploys starting together used to both read "nothing applied" and both apply it. The
    // migration is slow on purpose (two million rows) so the processes really overlap.
    let p = Project::new("migrate-race");
    p.ok(&["init", "--api"]);
    let out = p.ok(&["g", "migration", "slow_table"]);
    let file = out
        .split_whitespace()
        .find(|w| w.ends_with("slow_table.sql"))
        .unwrap()
        .to_string();
    std::fs::write(
        p.dir.join(&file),
        "-- +migrate Up\nCREATE TABLE slow (n INTEGER);\n\
         WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c WHERE x < 2000000)\n\
         INSERT INTO slow SELECT x FROM c;\n\n-- +migrate Down\nDROP TABLE slow;\n",
    )
    .unwrap();

    let children: Vec<std::process::Child> = (0..4)
        .map(|_| {
            Command::new(env!("CARGO_BIN_EXE_ob"))
                .args(["db", "migrate", "--yes"])
                .current_dir(&p.dir)
                .env("NO_COLOR", "1")
                .env("CI", "1")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    let mut applied_by = 0;
    for child in children {
        let out = child.wait_with_output().unwrap();
        let text = plain(&out);
        assert!(out.status.success(), "a concurrent migrate failed:\n{text}");
        if text.contains("Applied 1 migration") && text.contains("slow_table.sql") {
            applied_by += 1;
        }
    }
    assert_eq!(applied_by, 1, "exactly one process applies it");

    let conn = rusqlite::Connection::open(p.dir.join("storage/app.db")).unwrap();
    let rows: i64 = conn
        .query_row("SELECT COUNT(*) FROM slow", [], |r| r.get(0))
        .unwrap();
    let ledger: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM _orbita_migrations WHERE name LIKE '%slow_table%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!((rows, ledger), (2_000_000, 1));
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Starts a server whose only route takes about 1.5 s, asks it to stop with SIGTERM while that
/// request is in flight, and returns what the client got and whether the server exited cleanly.
#[cfg(unix)]
fn sigterm_during_a_request(name: &str, workers: &str) -> (String, bool) {
    use std::io::{Read, Write};
    let p = Project::new(name);
    let port = free_port();
    p.write(
        "slow.tyl",
        &format!(
            r#"local http = require("ob:http")
local router = require("ob:router")
local app = router.new():get("/slow", function(ctx)
    local t = os.clock()
    while os.clock() - t < 1.5 do end
    return ctx:text("finished")
end)
http.serve({{ host = "127.0.0.1", port = {port} }}, app:handler())
"#
        ),
    );
    let mut server = Command::new(env!("CARGO_BIN_EXE_ob"))
        .args(["run", "slow.tyl", "-A"])
        .current_dir(&p.dir)
        .env("ORBITA_WORKERS", workers)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    // Wait until it accepts connections.
    let addr = format!("127.0.0.1:{port}");
    let up = (0..100).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(100));
        std::net::TcpStream::connect(&addr).is_ok()
    });
    assert!(up, "the server did not start");

    let mut stream = std::net::TcpStream::connect(&addr).unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    stream
        .write_all(b"GET /slow HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(400));
    Command::new("kill")
        .args(["-TERM", &server.id().to_string()])
        .status()
        .unwrap();
    let mut reply = String::new();
    let _ = stream.read_to_string(&mut reply);

    let started = std::time::Instant::now();
    let clean = loop {
        match server.try_wait().unwrap() {
            Some(status) => break status.success(),
            None if started.elapsed() > std::time::Duration::from_secs(15) => {
                let _ = server.kill();
                break false;
            }
            None => std::thread::sleep(std::time::Duration::from_millis(100)),
        }
    };
    (reply, clean)
}

/// One GET over a plain socket; returns the whole reply.
fn http_get(port: u16, path: &str, extra_headers: &str) -> String {
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    write!(
        s,
        "GET {path} HTTP/1.1\r\nHost: x\r\n{extra_headers}Connection: close\r\n\r\n"
    )
    .unwrap();
    let mut reply = String::new();
    let _ = s.read_to_string(&mut reply);
    reply
}

#[test]
fn the_server_writes_one_access_line_per_request_with_its_id() {
    let p = Project::new("access-log");
    let port = free_port();
    p.write(
        "acc.tyl",
        &format!(
            r#"local http = require("ob:http")
local router = require("ob:router")
local app = router.new():get("/hello", function(ctx) return ctx:text("hi") end)
http.serve({{ host = "127.0.0.1", port = {port} }}, app:handler())
"#
        ),
    );
    let mut server = Command::new(env!("CARGO_BIN_EXE_ob"))
        .args(["run", "acc.tyl", "-A"])
        .current_dir(&p.dir)
        .env("LOG_FORMAT", "json")
        .env("NO_COLOR", "1")
        // The commands that change a database ask first; a test run has no terminal and no one to ask.
        .env("CI", "1")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let up = (0..100).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(100));
        std::net::TcpStream::connect(("127.0.0.1", port)).is_ok()
    });
    assert!(up, "the server did not start");

    let hello = http_get(port, "/hello", "X-Request-Id: acc-1\r\n");
    assert!(hello.contains("200") && hello.contains("hi"), "{hello}");
    http_get(port, "/missing", "");
    http_get(port, "/_orbita/health", "");
    // A pipe gets the access log in batches, every 50 ms: give the last lines time to go out.
    std::thread::sleep(std::time::Duration::from_millis(300));
    let _ = server.kill();
    let out = server.wait_with_output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();

    let lines: Vec<serde_json::Value> = text
        .lines()
        .filter(|l| l.starts_with('{'))
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter(|v| v["msg"] == "request")
        .collect();
    let hello = lines
        .iter()
        .find(|v| v["fields"]["path"] == "/hello")
        .unwrap_or_else(|| panic!("no access line for /hello:\n{text}"));
    assert_eq!(hello["fields"]["status"], 200, "{hello}");
    assert_eq!(hello["fields"]["method"], "GET", "{hello}");
    assert_eq!(hello["fields"]["request_id"], "acc-1", "{hello}");
    let missing = lines
        .iter()
        .find(|v| v["fields"]["path"] == "/missing")
        .unwrap_or_else(|| panic!("no access line for /missing:\n{text}"));
    assert_eq!(missing["fields"]["status"], 404, "{missing}");
    assert!(
        !text.contains("/_orbita/health"),
        "probes must not be logged:\n{text}"
    );
}

#[cfg(unix)]
#[test]
fn sigterm_lets_the_request_in_flight_finish_before_the_server_exits() {
    let (reply, clean) = sigterm_during_a_request("sigterm-single", "1");
    assert!(
        reply.contains("finished"),
        "the request was cut off: [{reply}]"
    );
    assert!(clean, "the server should exit successfully after draining");

    let (reply, clean) = sigterm_during_a_request("sigterm-workers", "2");
    assert!(
        reply.contains("finished"),
        "with workers the request was cut off: [{reply}]"
    );
    assert!(clean, "the cluster should exit successfully after draining");
}

#[test]
fn deprecation_warnings_print_once_and_can_be_silenced() {
    let p = Project::new("deprecation");
    p.write(
        "dep.tyl",
        "ob.deprecate('old_fn', 'new_fn')\nob.deprecate('old_fn', 'new_fn')\nob.deprecate('old_opt', 'new_opt', '3.0')\nprint('done')\n",
    );
    let out = p.ob(&["run", "dep.tyl", "--allow-read=."]);
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{err}");
    assert_eq!(
        err.matches("deprecated: old_fn will be removed in 2.0, use new_fn")
            .count(),
        1,
        "{err}"
    );
    assert!(
        err.contains("deprecated: old_opt will be removed in 3.0, use new_opt"),
        "{err}"
    );

    let quiet = run_with_env(
        &p,
        &["run", "dep.tyl", "--allow-read=."],
        &[("ORBITA_NO_DEPRECATIONS", "1")],
    );
    assert!(quiet.status.success());
    assert!(!String::from_utf8_lossy(&quiet.stderr).contains("deprecated:"));
}

#[test]
fn a_route_file_that_exports_the_removed_loader_fails_a_request_and_names_load() {
    let p = Project::new("removed-loader");
    p.ok(&["init", "--web"]);
    let layout = "src/apps/home/routes/_layout.tyl";
    let old = std::fs::read_to_string(p.dir.join(layout)).unwrap();
    assert!(old.contains("load = function"), "{old}");
    p.write(layout, &old.replace("load = function", "loader = function"));
    let out = p.ob(&["test"]);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!out.status.success(), "{text}");
    assert!(
        text.contains("loader") && text.contains("rename it to `load`"),
        "{text}"
    );
}

#[test]
fn the_removed_rate_limit_window_secs_option_fails_and_names_window() {
    let p = Project::new("removed-ratelimit");
    p.write(
        "rl.tyl",
        "local router = require('ob:router')\nrouter.rate_limit({ max = 1, window = '1m' })\nrouter.rate_limit({ max = 1, window_secs = 60 })\n",
    );
    let out = p.ob(&["run", "rl.tyl", "--allow-read=."]);
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(!out.status.success(), "{err}");
    assert!(
        err.contains("window_secs") && err.contains("removed") && err.contains("`window`"),
        "{err}"
    );
}

#[test]
fn health_endpoints_follow_the_database_the_app_opened() {
    let p = Project::new("health");
    p.ok(&["init", "--api"]);
    p.write(
        "probe.tyl",
        r#"local json = require("ob:json")
local router = require("ob:router")
local app = router.new()
local function ready(q)
    local r = app:handle({ method = "GET", path = "/_orbita/ready", query = q or {}, headers = {} })
    return r.status, json.decode(r.body)
end

-- No database opened yet: nothing to be unready about.
local s0 = ready()
print("before", s0)

local db = require("ob:db").default()
local s1, b1 = ready({ verbose = "1" })
print("open", s1, b1.checks.database.status, b1.checks.cache.status)

db:close()
local s2, b2 = ready({ verbose = "1" })
print("closed", s2, b2.status, b2.checks.database.status, b2.checks.database.error ~= nil)
"#,
    );
    let out = p.ok(&[
        "run",
        "probe.tyl",
        "--allow-read=.",
        "--allow-write=storage",
    ]);
    assert!(out.contains("before\t200"), "{out}");
    assert!(out.contains("open\t200\tup\tup"), "{out}");
    assert!(
        out.contains("closed\t503\tunavailable\tdown\ttrue"),
        "{out}"
    );
}

const ONE_ROW_TEST: &str = r#"local db = require("ob:db").default()
describe("notes", function()
    test("starts empty, then holds exactly one row", function()
        db:exec("INSERT INTO notes (title) VALUES ('a')")
        local rows = db:query("SELECT COUNT(*) AS c FROM notes")
        expect(rows[1].c).to_be(1)
    end)
end)
"#;

fn two_suites_project(name: &str) -> Project {
    let p = Project::new(name);
    p.ok(&["init", "--api"]);
    // The scaffold's own test would also use the target database; keep only ours.
    let _ = std::fs::remove_file(p.dir.join("src/apps/items/items_test.tyl"));
    add_notes_migration(&p, "create_notes", "notes");
    p.write("src/a_test.tyl", ONE_ROW_TEST);
    p.write("src/b_test.tyl", ONE_ROW_TEST);
    p
}

#[test]
fn test_database_reset_gives_every_suite_a_clean_schema() {
    let p = two_suites_project("test-reset");
    let target = "storage/suite_test.db";

    // Without a reset the second suite sees the first one's row.
    let dirty = p.ob(&["test", "--database", target]);
    let text = plain(&dirty);
    assert!(
        !dirty.status.success(),
        "second suite should fail without --reset:\n{text}"
    );
    assert!(
        text.contains("Using database: storage/suite_test.db"),
        "{text}"
    );

    let clean = p.ob(&["test", "--database", target, "--reset"]);
    let text = plain(&clean);
    assert!(clean.status.success(), "{text}");
    assert!(
        text.contains("reset: dropped") && text.contains("applied 1 migration"),
        "{text}"
    );
    assert!(text.contains("2 passed, 0 failed"), "{text}");
}

#[test]
fn test_reset_needs_an_explicit_database_and_refuses_production() {
    let p = two_suites_project("test-reset-guards");
    let no_db = p.ob(&["test", "--reset"]);
    assert!(!no_db.status.success());
    assert!(plain(&no_db).contains("--database"), "{}", plain(&no_db));

    let prod = run_with_env(
        &p,
        &["test", "--database", "storage/suite_test.db", "--reset"],
        &[
            ("APP_ENV", "production"),
            ("APP_SECRET", "x".repeat(40).as_str()),
        ],
    );
    assert!(!prod.status.success());
    assert!(plain(&prod).contains("production"), "{}", plain(&prod));
    assert!(
        !p.exists("storage/suite_test.db"),
        "nothing may be touched when refused"
    );
}

#[test]
fn reset_only_runs_against_a_database_named_for_tests() {
    let p = two_suites_project("test-reset-name");
    let out = p.ob(&["test", "--database", "storage/app.db", "--reset"]);
    let text = plain(&out);
    assert!(!out.status.success(), "{text}");
    assert!(
        text.contains("does not look like a test database"),
        "{text}"
    );
    // Refused before touching anything.
    assert!(!text.contains("reset: dropped"), "{text}");

    let url = p.ob(&[
        "test",
        "--database",
        "postgres://u:hunter2@127.0.0.1:1/orbita",
        "--reset",
    ]);
    let text = plain(&url);
    assert!(
        text.contains("does not look like a test database"),
        "{text}"
    );
    assert!(!text.contains("hunter2"), "{text}");
}

/// Rows in `items` of the project's development database (a fresh scaffold ships migrations).
fn dev_items(p: &Project) -> Option<i64> {
    let db = p.dir.join("storage/app.db");
    if !db.is_file() {
        return None;
    }
    let conn = rusqlite::Connection::open(db).ok()?;
    conn.query_row("SELECT COUNT(*) FROM items", [], |r| r.get(0))
        .ok()
}

#[test]
fn ob_test_filter_runs_only_the_matching_tests() {
    let p = Project::new("filtered");
    p.ok(&["init", "--api"]);

    let by_name = p.ok(&["test", "--filter", "404"]);
    assert!(by_name.contains("1 passed, 0 failed"), "{by_name}");
    assert!(by_name.contains("an unknown item"), "{by_name}");
    assert!(!by_name.contains("the price is stored"), "{by_name}");

    // The path of a file selects all of its tests, whatever their names.
    let by_file = p.ok(&["test", "--filter", "ITEMS_TEST"]);
    assert!(by_file.contains("5 passed, 0 failed"), "{by_file}");

    // A filter that matches nothing is a failure, not a green run.
    let none = p.ob(&["test", "--filter", "no-such-test"]);
    assert!(!none.status.success(), "{}", plain(&none));
    assert!(plain(&none).contains("No test matches 'no-such-test'"));
}

#[test]
fn ob_test_leaves_the_development_database_alone() {
    // With the scaffold's config.test.toml: the suite passes and storage/app.db is not written.
    let p = Project::new("isolated");
    p.ok(&["init", "--api"]);
    assert!(p.exists("config.test.toml"));
    let out = p.ok(&["test"]);
    assert!(out.contains("0 failed"), "{out}");
    assert!(!out.contains("warning: tests will use"), "{out}");
    assert_eq!(
        dev_items(&p),
        None,
        "tests must not create or fill storage/app.db"
    );

    // An explicit APP_ENV wins: `development` has no profile file here, so the dev database is used.
    let dev = run_with_env(&p, &["test"], &[("APP_ENV", "development")]);
    assert!(dev.status.success(), "{}", plain(&dev));
    assert!(
        dev_items(&p).is_some(),
        "APP_ENV=development must reach the dev database"
    );
}

#[test]
fn ob_test_warns_when_it_would_write_to_a_real_database() {
    let p = Project::new("not-isolated");
    p.ok(&["init", "--api"]);
    std::fs::remove_file(p.dir.join("config.test.toml")).unwrap();
    let out = p.ob(&["test"]);
    let text = plain(&out);
    assert!(out.status.success(), "{text}");
    assert!(
        text.contains("warning: tests will use the database 'storage/app.db'"),
        "{text}"
    );
    assert!(text.contains("config.test.toml"), "{text}");

    // `--database` is an explicit choice: no warning.
    let chosen = p.ob(&["test", "--database", ":memory:"]);
    assert!(
        !plain(&chosen).contains("warning: tests will use"),
        "{}",
        plain(&chosen)
    );

    // A project that does not use a database is not nagged.
    let cli = Project::new("not-isolated-cli");
    cli.ok(&["init", "--cli"]);
    assert!(!plain(&cli.ob(&["test", "--allow-read=."])).contains("warning: tests will use"));
}

#[test]
fn test_database_urls_are_printed_without_credentials() {
    let p = Project::new("test-redact");
    p.ok(&["init", "--api"]);
    let _ = std::fs::remove_file(p.dir.join("src/apps/items/items_test.tyl"));
    let out = p.ok(&[
        "test",
        "--database",
        "postgres://user:s3cret@127.0.0.1:1/app",
    ]);
    assert!(
        out.contains("Using database: postgres://127.0.0.1:1/app"),
        "{out}"
    );
    assert!(!out.contains("s3cret"), "{out}");
}

#[test]
fn an_unknown_key_in_a_built_in_section_stops_the_app_and_is_named() {
    let p = Project::new("config-unknown-key");
    p.ok(&["init", "--api"]);
    replace_in(
        &p,
        "config.toml",
        "[mail]\n",
        "[mail]\nhots = \"smtp.example.com\"\n",
    );

    for args in [
        &["run", "src/main.tyl"][..],
        &["test"],
        &["routes"],
        &["db", "status"],
    ] {
        let out = p.ob(args);
        let text = plain(&out);
        assert!(
            !out.status.success(),
            "`ob {}` should refuse:\n{text}",
            args.join(" ")
        );
        assert!(text.contains("unknown key `hots` in [mail]"), "{text}");
        assert!(text.contains("did you mean `host`?"), "{text}");
    }
    // `doctor` reports it instead of refusing to start.
    let doc = p.ob(&["doctor"]);
    assert!(!doc.status.success());
    assert!(plain(&doc).contains("config schema"), "{}", plain(&doc));
}

#[test]
fn custom_sections_and_fresh_scaffolds_pass_validation() {
    for kind in ["--web", "--api", "--cli"] {
        let p = Project::new(&format!("config-ok{kind}"));
        p.ok(&["init", kind]);
        p.ok(&["config", "show"]);
    }
    let p = Project::new("config-custom");
    p.ok(&["init", "--api"]);
    let mut cfg = std::fs::read_to_string(p.dir.join("config.toml")).unwrap();
    cfg.push_str("\n[features]\nbeta_dashboard = true\n");
    std::fs::write(p.dir.join("config.toml"), cfg).unwrap();
    assert!(p.ok(&["config", "show"]).contains("beta_dashboard = true"));
    p.ok(&["doctor"]);
}

#[test]
fn config_show_resolves_overrides_and_masks_secrets() {
    let p = Project::new("config-show");
    p.ok(&["init", "--api"]);
    p.write(
        "config.local.toml",
        "[app]\nsecret = \"local-secret-value-0123456789\"\n[mail]\npass = \"smtp-pass\"\n",
    );
    let out = run_with_env(
        &p,
        &["config", "show"],
        &[
            ("PORT", "4321"),
            (
                "DATABASE_URL",
                "postgres://user:s3cret@db.internal:5432/app",
            ),
        ],
    );
    let text = plain(&out);
    assert!(out.status.success(), "{text}");
    assert!(
        text.contains("port = 4321"),
        "env override missing:\n{text}"
    );
    assert!(text.contains("postgres://db.internal:5432/app"), "{text}");
    for leaked in ["local-secret-value", "smtp-pass", "s3cret"] {
        assert!(!text.contains(leaked), "{leaked} leaked:\n{text}");
    }
    assert!(text.contains("secret = \"***\""), "{text}");

    let json = run_with_env(&p, &["config", "show", "--json"], &[]);
    let v: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(v["app"]["secret"], "***");
    assert!(v["server"]["port"].is_number());
}

#[test]
fn a_wrongly_typed_value_fails_loudly_instead_of_resetting_the_config() {
    let p = Project::new("config-bad-type");
    p.ok(&["init", "--api"]);
    replace_in(&p, "config.toml", "port = 3000", "port = \"abc\"");
    let out = p.ob(&["routes"]);
    assert!(!out.status.success());
    assert!(plain(&out).contains("invalid value"), "{}", plain(&out));
}

#[test]
fn the_cache_section_of_config_toml_is_applied() {
    let p = Project::new("cache-config");
    p.write(
        "config.toml",
        "[cache]\ndriver = \"sqlite\"\npath = \"storage/c.db\"\n",
    );
    // Two separate processes: the value only survives if the sqlite driver was switched on.
    assert_eq!(
        p.ok(&[
            "eval",
            "--allow-read=storage",
            "--allow-write=storage",
            "local c = require('ob:cache'); c.set('k', 'v', 60); print(c.driver())"
        ])
        .trim(),
        "sqlite"
    );
    assert_eq!(
        p.ok(&[
            "eval",
            "--allow-read=storage",
            "--allow-write=storage",
            "print(require('ob:cache').get('k'))"
        ])
        .trim(),
        "v"
    );
}

/// Ctrl+C on `ob run --watch` with a server and an open connection must end the process; a watch
/// that survived left a server holding the port after the terminal was closed.
#[cfg(unix)]
#[test]
fn ctrl_c_ends_watch_mode_even_with_a_connection_open() {
    use std::io::Write;
    let p = Project::new("watch-sigint");
    let port = free_port();
    p.write(
        "w.tyl",
        &format!(
            r#"local http = require("ob:http")
local router = require("ob:router")
local app = router.new():get("/hello", function(ctx) return ctx:text("hi") end)
http.serve({{ host = "127.0.0.1", port = {port} }}, app:handler())
"#
        ),
    );
    let mut server = Command::new(env!("CARGO_BIN_EXE_ob"))
        .args(["run", "--watch", "w.tyl", "-A"])
        .current_dir(&p.dir)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let addr = format!("127.0.0.1:{port}");
    let up = (0..100).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(100));
        std::net::TcpStream::connect(&addr).is_ok()
    });
    assert!(up, "the server did not start");

    // A keep-alive connection that stays open while the signal arrives.
    let mut idle = std::net::TcpStream::connect(&addr).unwrap();
    idle.write_all(b"GET /hello HTTP/1.1\r\nHost: x\r\n\r\n")
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));

    Command::new("kill")
        .args(["-INT", &server.id().to_string()])
        .status()
        .unwrap();
    let started = std::time::Instant::now();
    let stopped = loop {
        if server.try_wait().unwrap().is_some() {
            break true;
        }
        if started.elapsed() > std::time::Duration::from_secs(12) {
            let _ = server.kill();
            break false;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    assert!(stopped, "Ctrl+C did not end `ob run --watch`");
}

#[test]
fn ob_run_lists_scripts_and_runs_custom_commands_with_flags() {
    let p = Project::new("run-unified");
    p.ok(&["init", "--api"]);
    p.write(
        "src/commands/greet.tyl",
        r#"
local out = {}
for i = 1, #ob.args do
    table.insert(out, ob.args[i])
end
print("GREET:" .. table.concat(out, "|"))
"#,
    );

    let list_out = p.ok(&["run"]);
    assert!(
        list_out.contains("Scripts in ob.toml") && list_out.contains("dev"),
        "expected scripts section:\n{list_out}"
    );
    assert!(
        list_out.contains("Custom commands in src/commands/") && list_out.contains("greet"),
        "expected custom commands section:\n{list_out}"
    );

    let run_out = p.ok(&["run", "greet", "--loud", "--count=3", "orbita"]);
    assert!(
        run_out.contains("GREET:--loud|--count=3|orbita"),
        "expected forwarded flags and args:\n{run_out}"
    );
}
