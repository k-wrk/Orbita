use std::path::{Path, PathBuf};

use anyhow::Result;

struct DocEntry {
    topic: &'static str,
    title: &'static str,
    /// Short summary, used when the topic has no full guide.
    body: &'static str,
}

include!(concat!(env!("OUT_DIR"), "/guides.rs"));

/// The full guide behind a topic, when there is one.
fn guide_for_topic(topic: &str) -> Option<&'static str> {
    let slug = match topic {
        "ob:router" => "fullstack/meta-framework",
        "ob:db" => "stdlib/db",
        "ob:mongo" => "stdlib/mongo",
        "ob:cache" => "stdlib/cache",
        "ob:auth" => "stdlib/auth",
        "ob:cli" => "stdlib/cli",
        "templates" => "fullstack/templates",
        "typelua" => "typelua/index",
        _ => return None,
    };
    guide_by_slug(slug)
}

fn guide_by_slug(slug: &str) -> Option<&'static str> {
    GUIDES.iter().find(|(s, _)| *s == slug).map(|(_, b)| *b)
}

/// A guide named by its path (`stdlib/db`) or, when unique, by its file name (`testing-guide`).
fn find_guide(name: &str) -> Option<&'static str> {
    let n = name.trim().trim_end_matches(".md").to_ascii_lowercase();
    if let Some(b) = guide_by_slug(&n) {
        return Some(b);
    }
    let mut hits = GUIDES
        .iter()
        .filter(|(s, _)| s.rsplit('/').next() == Some(n.as_str()));
    match (hits.next(), hits.next()) {
        (Some((_, b)), None) => Some(*b),
        _ => None,
    }
}

const DOC_TOPICS: &[DocEntry] = &[
    DocEntry {
        topic: "typelua",
        title: "TypeLua (.tyl) Language Quick Reference",
        body: r#"# TypeLua (.tyl)
- Modern Lua with optional gradual static typing (100% compatible with .lua).
- Variables: `local x: number = 10`, `local name: string? = nil`.
- String interpolation: `` `Hello, {name}!` `` or concatenation `..`.
- Not-equal is `~=` (never `!=`). Only `false` and `nil` are falsy (0 and "" are truthy).
- Inline conditional expression: `local label = if ok then "yes" else "no"`.
- Types: `type User = { id: number, role: "admin" | "member" }`.
- Native OOP: `local Foo = ob.class(Base?)` with `function Foo:init(...)`.
- Path aliases: `require("@src/apps/posts/model")` -> `src/apps/posts/model.tyl`, or custom `[paths]` in `ob.toml`.
"#,
    },
    DocEntry {
        topic: "ob:router",
        title: "ob:router — Fullstack File-Based & Fluent Router",
        body: r#"# ob:router
local router = require("ob:router")
local app = router.new()
    :static("/public", "public")
    :use(router.security_headers())
    :use(router.csrf())
    :use(router.cors({ origin = "*" }))
    :use(router.rate_limit({ max = 120, window = 60 }))
    :mount("/", "src/apps/posts/routes")

- File-based routes: `index.tyl`+`.html`, `[id].tyl`, `[...slug].tyl`, `_layout.html` (`<slot />`), `_404.html`, `_error.html`.
- Route module exports `{ components = {...}, load = function(ctx) return {...} end, action = function(ctx) ... end }`.
- Context helpers: `ctx.params`, `ctx.query`, `ctx.cookies`, `ctx:form()`, `ctx:json_body()`, `ctx:files()`, `ctx:validate(rules)`, `ctx:set_cookie()`, `ctx:clear_cookie()`, `ctx:flash(kind, msg)`, `ctx:json(tbl, status?)`, `ctx:redirect(url, status?)`, `ctx:not_found()`.
- Dev Profiler: GET `/__orbita/debug` (when APP_ENV ~= "production").
"#,
    },
    DocEntry {
        topic: "ob:db",
        title: "ob:db — SQLite, PostgreSQL & MySQL ORM + Migrations",
        body: r#"# ob:db
local db = require("ob:db")
local conn = db.default() -- reads config.toml [database].path/url or ORBITA_DB / DATABASE_URL
-- Supports SQLite (`storage/app.db`, `:memory:`), PostgreSQL (`postgres://...`), MySQL (`mysql://...`).
-- `conn:driver()` returns "sqlite" | "postgres" | "mysql".

local Posts = conn:table("posts", {
    id = db.integer():primary_key():auto_increment(),
    title = db.text():not_null(),
    done = db.boolean():default(false),
    created_at = db.datetime():default_now(),
})
conn:create_tables(Posts)

-- ActiveRecord shortcuts: :find(id), :find_by({...}), :all(), :count(), :exists(id), :create({...}), :insert({...}), :update(id, {...}), :destroy(id)
-- Fluent SQL DSL: :select({cols}):join(tbl, left_col, right_col):left_join(tbl, left_col, right_col):where(col, op, value) or :where({col = value}):order_by(col, "desc"):limit(n):offset(n):all() / :first() / :count()
-- Transactions: conn:transaction(function() ... end)
-- CLI Migrations: `ob g migration <name>`, `ob db migrate`, `ob db rollback [--steps N]`, `ob db seed`, `ob db status`.
"#,
    },
    DocEntry {
        topic: "ob:mongo",
        title: "ob:mongo — MongoDB Document Store + ActiveRecord-style ORM",
        body: r#"# ob:mongo
local mongo = require("ob:mongo")
local client = mongo.default() -- reads config.toml [mongo].url or MONGODB_URL
-- mongo.connect("mongodb://127.0.0.1:27017/orbita", { pool_size = 4, timeout_ms = 30000 })
-- mongo.driver() returns "mongodb".

local db = client:database()
local Users = db:collection("users") -- a collection doubles as the model

-- ActiveRecord shortcuts: :find(id), :find_by({...}), :all(), :count({...}), :exists({...}), :create({...}), :insert({...}), :update(id, {...}), :toggle(id, "col"), :destroy(id)
-- Fluent DSL: :where({...}) / :where("col", "op", value), :where_like(col, "%pat%"), :where_regex(col, "pat", "i"), :order_by(col, "desc"), :select("a","b"), :limit(n), :offset(n), :all() / :first() / :count()
-- Update/Delete builders: Users:update({...}):where({...}):exec(), Users:delete():where({...}):exec()
-- Raw: :insert_one, :insert_many, :find_all, :find_one, :update_one, :delete_one, :delete_many, :distinct, :aggregate, :create_index, :list_indexes, :drop
-- Safety: server-side JS operators ($where, $function) are rejected unless you pass { allow_server_side_js = true }.
-- Options: mongo.connect(uri, { pool_size = 4, timeout_ms = 30000, default_limit = 1000, allow_server_side_js = false })
-- Filters accept BSON operators ($gt, $gte, $lt, $lte, $in, $nin, $exists, $or, $and, ...) and SQL-style aliases (>, >=, <, <=, =, !=).
"#,
    },
    DocEntry {
        topic: "ob:cache",
        title: "ob:cache — Memory, SQLite (Solid Cache) & Redis Caching",
        body: r#"# ob:cache
local cache = require("ob:cache")
-- Drivers: cache.use("memory") | cache.use("sqlite", { path = "storage/cache.db" }) | cache.use("redis", { url = "redis://127.0.0.1/" })
-- API: cache.get(key), cache.set(key, val, ttl_secs?), cache.has(key), cache.delete(key), cache.delete_prefix(prefix), cache.clear(), cache.remember(key, ttl, fn), cache.configure({ max_entries = 10000 }), cache.stats(), cache.driver().
-- HTTP asset cache: `app:static` sends ETag + 304 Not Modified + Cache-Control; templates have `{{ asset('styles.css') }}`.
"#,
    },
    DocEntry {
        topic: "ob:auth",
        title: "ob:auth & ob:crypto — JWT, Signed Cookies, Argon2id & Policies",
        body: r#"# ob:auth & ob:crypto
local auth = require("ob:auth")
local crypto = require("ob:crypto")

-- JWT (HS256, uses APP_SECRET if secret omitted):
local token = auth.jwt_sign({ sub = 42, role = "admin" }, nil, { ttl = 3600 })
local payload, err = auth.jwt_verify(token)

-- Signed cookie values (HMAC-SHA256):
local signed = auth.sign_value("sid_123")
local sid = auth.verify_value(signed)

-- Policies / Gates:
auth.define("edit-post", function(user, post) return user and user.id == post.author_id end)
auth.can(user, "edit-post", post)       -- boolean
auth.authorize(user, "edit-post", post) -- throws 403 Forbidden if false

-- Argon2id passwords: crypto.hash_password(pw), crypto.verify_password(pw, hash), crypto.random_hex(32).
-- Generator: `ob g auth`.
"#,
    },
    DocEntry {
        topic: "ob:cli",
        title: "ob:cli — Subcommand Parser, Terminal UI & Custom Commands",
        body: r#"# ob:cli
local cli = require("ob:cli")
local app = cli.new("tool", "1.0.0", "Description")
app:command("prune", "Prune records", {
    { name = "days", flag = "--days", type = "number", default = 30 },
    { name = "dry_run", flag = "--dry-run", type = "boolean", default = false },
}, function(args, io)
    io.title("Pruning")
    io.box("Summary", "Days: " .. tostring(args.days))
    io.table({ "Key", "Val" }, { { "Dry run", args.dry_run } })
    io.progress(10, 10, "Done")
    io.success("Finished!")
end)
app:run()
-- Custom project commands: `ob g command <name>` -> `src/commands/<name>.tyl`, run via `ob cmd <name> [args]`.
-- Standalone CLI project: `ob init my-tool --cli`.
"#,
    },
    DocEntry {
        topic: "ob:i18n",
        title: "ob:i18n — Localization (TOML/JSON Catalogs)",
        body: r#"# ob:i18n
local i18n = require("ob:i18n")
i18n.set_locale("pt-BR") -- loads locales/pt-BR.toml or locales/pt-BR.json automatically
i18n.load("en", { welcome = "Hello, :name!" })
local msg = i18n.t("errors.required", { field = "email" })
"#,
    },
    DocEntry {
        topic: "templates",
        title: "HTML Templates (.html) & Reactive Islands (.luax)",
        body: r#"# HTML Templates (.html)
- Interpolation: `{{ expr }}` (escaped), `{{{ raw_html }}}` (raw).
- Control flow: `@if (cond) { ... } @else if (...) { ... } @else { ... }` and `@for (item in list) { ... } @empty { ... }`.
- Bindings: `:class="..."`, `:checked="flag"`, `@click="fn"`, `<slot />`, `<MyComp :prop="val" />`, `{{ asset('styles.css') }}`.
- Reactive Islands (`.luax` in `src/**/islands/`): auto-compiled to `public/islands/*.js` in `--watch` & `ob build --compile`.
  Use `reactive({ ... })` (local state or shared top-level store), `signal(v)`, `computed(fn)`, and `require("./store")` -> ES `import`.
"#,
    },
    DocEntry {
        topic: "cli",
        title: "Orbita (ob) CLI Commands",
        body: r#"# ob CLI Commands
- `ob init [name] [--web | --api | --cli | --agent | --no-agent]`
- `ob g app|route|component|migration|model|auth|command <target>` (`ob g model Post title:string:required`)
- `ob run [--watch] [--allow-net --allow-read=. --allow-write=storage] <file|script>`
- `ob test [path] [--database URL [--reset]]` (run against SQLite / Postgres / MySQL; --reset drops all tables before each file)
- `ob db migrate [--generate [--name N]] | rollback [--steps N] | seed [path] | status | prepare [--no-seed]`
- `ob cmd [name] [args...]` (custom commands in src/commands/)
- `ob console` / `ob tinker` (project-aware REPL)
- `ob build <entry> --compile [-o dist/app]` (single-file binary)
- `ob build <file> --target js [-o out.js]`
- `ob tailwind [args...]` (auto-downloads standalone Tailwind v4 CLI)
- `ob fmt` | `ob lint` | `ob lsp`
- `ob config show [--json]` (resolved config, secrets masked; config is validated before the app starts)
- `ob doctor [--json] [--strict]` (environment check) | `ob routes [file] [--json]` (routing table)
- `ob docs [topic]` | `ob search <query>`
"#,
    },
];

/// The text `ob docs [topic]` prints.
pub fn docs_text(topic: Option<&str>) -> Result<String> {
    let mut out = String::new();
    match topic {
        None => {
            out.push_str("Orbita Offline Reference (`ob docs <topic>`):\n\n");
            for entry in DOC_TOPICS {
                out.push_str(&format!("  {:<12} {}\n", entry.topic, entry.title));
            }
            out.push_str("\nEvery guide is bundled too: `ob docs <guide>`, for example:\n");
            for (slug, body) in GUIDES {
                let title = body
                    .lines()
                    .find_map(|l| l.strip_prefix("# "))
                    .unwrap_or("");
                out.push_str(&format!("  {slug:<34} {title}\n"));
            }
            out.push_str("\nSearch across everything: ob search <query>\n");
            out.push_str("Online docs & llms.txt:   https://k-wrk.github.io/Orbita/llms.txt\n");
        }
        Some(q) => {
            let needle = q.trim().to_ascii_lowercase();
            if let Some(entry) = DOC_TOPICS.iter().find(|e| {
                e.topic.eq_ignore_ascii_case(&needle)
                    || e.topic
                        .trim_start_matches("ob:")
                        .eq_ignore_ascii_case(&needle)
            }) {
                let body = guide_for_topic(entry.topic).unwrap_or(entry.body);
                return Ok(format!("{}\n", body.trim()));
            }
            if let Some(body) = find_guide(&needle) {
                return Ok(format!("{}\n", body.trim()));
            }
            anyhow::bail!(
                "unknown docs topic '{q}'. Run `ob docs` to list available topics or `ob search {q}`."
            );
        }
    }
    Ok(out)
}

pub fn print_docs(topic: Option<&str>) -> Result<()> {
    print!("{}", docs_text(topic)?);
    Ok(())
}

/// The text `ob search <query>` prints: every summary topic and every bundled guide.
pub fn search_text(query: &str) -> Result<String> {
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() {
        anyhow::bail!("search query cannot be empty");
    }
    let mut out = String::new();
    let mut hits = 0usize;
    let mut seen_guides: Vec<&str> = Vec::new();
    let report = |label: String, title: &str, body: &str, out: &mut String| {
        let lines: Vec<&str> = body
            .lines()
            .filter(|l| l.to_ascii_lowercase().contains(&needle))
            .map(str::trim)
            .collect();
        if lines.is_empty() && !title.to_ascii_lowercase().contains(&needle) {
            return false;
        }
        out.push_str(&format!("[{label}] {title}\n"));
        for l in lines.iter().take(4) {
            out.push_str(&format!("  {l}\n"));
        }
        out.push('\n');
        true
    };
    for entry in DOC_TOPICS {
        // A topic backed by a full guide is reported through the guide.
        if let Some(g) = guide_for_topic(entry.topic) {
            seen_guides.push(g);
            if report(entry.topic.to_string(), entry.title, g, &mut out) {
                hits += 1;
            }
        } else if report(entry.topic.to_string(), entry.title, entry.body, &mut out) {
            hits += 1;
        }
    }
    for (slug, body) in GUIDES {
        if seen_guides.contains(body) {
            continue;
        }
        let title = body
            .lines()
            .find_map(|l| l.strip_prefix("# "))
            .unwrap_or(slug);
        if report(slug.to_string(), title, body, &mut out) {
            hits += 1;
        }
    }
    if hits == 0 {
        out.push_str(&format!(
            "No documentation matches for '{query}'. Run `ob docs` to list topics.\n"
        ));
    }
    Ok(out)
}

pub fn search_docs(query: &str) -> Result<()> {
    // The result of each topic ends with a blank line; the last one is `ob`'s own, printed after
    // every command.
    println!("{}", search_text(query)?.trim_end());
    Ok(())
}

/// Generates an `AGENTS.md` guide in `project_dir` tailored for AI coding agents
/// (Claude Code, Cursor, Codex, Antigravity).
/// An `AGENTS.md` that already exists is kept as it is.
pub fn generate_agents_md(project_dir: &Path) -> Result<PathBuf> {
    let path = project_dir.join("AGENTS.md");
    if path.exists() {
        return Ok(path);
    }
    let content = r#"# AGENTS.md — Orbita Project Guide for AI Coding Agents

This project uses **Orbita (`ob`)** with **TypeLua (`.tyl`)** — modern Lua with optional gradual static typing, zero Node.js required.

## Essential Commands
- **Dev server (Live Reload):** `ob run dev` (or `ob run --watch --allow-net --allow-read=. --allow-write=storage src/main.tyl`)
- **Tests:** `ORBITA_DB=:memory: ob test --allow-env=ORBITA_DB --allow-read=.`
- **Migrations:** `ob db migrate` · `ob db rollback` · `ob db seed` · `ob db status`
- **Generators:** `ob g app <name>` · `ob g route <app>/<path>` · `ob g component <app>/<name>` · `ob g migration <name>` · `ob g auth` · `ob g command <name>`
- **Custom commands:** `ob cmd <name>` (files in `src/commands/`)
- **Quality:** `ob fmt` · `ob lint`
- **Offline Reference (use before guessing APIs!):** `ob docs` · `ob docs ob:db` · `ob search <term>`
- **Single-file binary:** `ob build src/main.tyl --compile -o dist/app`

## TypeLua (`.tyl`) Rules
- Use `local` for all variables and functions.
- Not-equal is `~=` (never `!=`). Logical operators are `and`, `or`, `not`.
- Only `false` and `nil` are falsy (`0` and `""` are truthy).
- Arrays are 1-indexed (`list[1]`, `#list`, `ipairs(list)`).
- Inline conditional expression: `local x = if cond then a else b`.
- Use `@src/...` path alias (or `[paths]` in `ob.toml`) instead of brittle `../../` imports:
  `local Posts = require("@src/apps/posts/model")`.

## Architecture Conventions
- **Build vs Runtime:** `ob.toml` holds project metadata, `[paths]`, `[scripts]`, and `[embed]`; `config.toml` (+ `HOST`, `PORT`, `ORBITA_DB`/`DATABASE_URL`) holds runtime config.
- **Modular Apps:** Organize features in `src/apps/<name>/` (`model.tyl`, `routes/`, `components/`, `middleware.tyl`, `*_test.tyl`).
- **Views (`--web`):** Prefer paired `.tyl` + `.html` templates (`@if`, `@for ... @empty`, `{{ expr }}`, `:attr`, `<slot />`, `{{ asset('styles.css') }}`). Avoid JSX on the server.
- **Browser Islands:** Place small interactive widgets in `src/**/islands/*.luax` using `reactive({...})` or `signal(...)` (avoid `useState`). They compile automatically to `public/islands/*.js` in `--watch` and `ob build --compile`.
- **Database (`ob:db`):** Works identically on SQLite, PostgreSQL, and MySQL. Use `?` placeholders everywhere (automatically rewritten to `$1, $2` on Postgres).
- **Security:** Always pass `ctx:validate(rules)` on input, keep `router.csrf()` enabled on HTML forms, use `ob:crypto` Argon2id for passwords, and `ob:auth` for HS256 JWT, signed cookies, and Policies/Gates.

## Working Rules
- **Generate first, edit second.** Before you create a file by hand, check whether a generator writes it: `ob g app`, `route`, `component`, `model`, `resource`, `auth`, `migration`, `locale`, `icon`, `command`, and `ob resource apply` (it prints the migration it will write). Run the generator, run `ob test`, then edit only what is specific to this project. Do not rewrite a generated file from scratch; if the structure changes, generate again and merge. If no generator covers the case, write it by hand and tell the user that you did.
- **Check before a commit:** run `ob fmt && ob test && ob lint`. Use `--json` when you need to read the result (`ob test --json`, `ob lint --json`, `ob db status --json`).
- **Say what was not checked.** `ob test` and `ob lint` end with a "Not verified" / "Not checked" line (and `summary.not_verified` in JSON). Pass it on to the user; do not describe a green run as more than it is. Look at a page in a browser before you say a page is done.
- **Commit locally. Never push, publish, deploy or delete data unless the user asked for that exact action.**
- **Databases:** `ob db migrate`, `rollback`, `seed` and `ob resource apply` show what will change and ask first. Without a terminal they need `--yes`: add it only when the user has told you to change that database. Never run them on a database you did not create. Take a backup with `ob db backup` before a change you cannot undo.
- Do not copy names from this project into framework code or docs.
"#;
    std::fs::write(&path, content)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topics_print_the_full_bundled_guide() {
        let db = docs_text(Some("ob:db")).unwrap();
        assert!(
            db.lines().count() > 200,
            "only {} lines",
            db.lines().count()
        );
        assert!(db.starts_with("# Database & Query Builder"));
        // Topics without a guide keep their summary.
        assert!(docs_text(Some("ob:i18n")).unwrap().contains("set_locale"));
    }

    #[test]
    fn any_guide_is_reachable_by_path_or_unique_file_name() {
        let a = docs_text(Some("guides/testing-guide")).unwrap();
        let b = docs_text(Some("testing-guide")).unwrap();
        assert_eq!(a, b);
        assert!(
            docs_text(Some("tooling/doctor-and-routes"))
                .unwrap()
                .contains("ob doctor")
        );
        assert!(docs_text(Some("no-such-guide")).is_err());
    }

    #[test]
    fn the_listing_names_guides_and_the_blog_is_not_bundled() {
        let list = docs_text(None).unwrap();
        assert!(list.contains("stdlib/db") && list.contains("tooling/doctor-and-routes"));
        assert!(GUIDES.iter().all(|(s, _)| !s.starts_with("blog/")));
        assert!(GUIDES.len() > 60, "{}", GUIDES.len());
    }

    #[test]
    fn search_covers_guides_that_have_no_summary_topic() {
        // `schema-derived` appears only in the db guide; `modes_sha256`-style needles in no summary.
        let r = search_text("Schema-derived migrations").unwrap();
        assert!(r.contains("[ob:db]"), "{r}");
        let r = search_text("ob doctor").unwrap();
        assert!(r.contains("[tooling/doctor-and-routes]"), "{r}");
        assert!(
            search_text("zzz-nothing-matches-this")
                .unwrap()
                .contains("No documentation matches")
        );
        assert!(search_text("  ").is_err());
    }

    #[test]
    fn the_agent_guide_carries_the_working_rules() {
        let dir = std::env::temp_dir().join(format!("ob-agents-md-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let text = std::fs::read_to_string(generate_agents_md(&dir).unwrap()).unwrap();
        for needle in [
            "ob fmt && ob test && ob lint",
            "Never push, publish, deploy or delete data",
            "Not verified",
            "ob resource apply",
        ] {
            assert!(text.contains(needle), "AGENTS.md lacks {needle:?}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn docs_and_search_find_builtin_topics() {
        assert!(print_docs(None).is_ok());
        assert!(print_docs(Some("ob:db")).is_ok());
        assert!(print_docs(Some("auth")).is_ok());
        assert!(search_docs("jwt").is_ok());
    }
}
