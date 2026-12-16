use super::kit;
use super::*;

/// Initializes a complete web project in the canonical Orbita layout
/// (`ob.toml`, `.gitignore`, `public/`, `storage/`, `src/app.tyl`, `src/main.tyl`, `src/apps/home/`).
pub fn init_web_project(project_dir: &Path, name: Option<String>) -> Result<Vec<PathBuf>> {
    let orbita_pin = crate::toolchain::default_pin();
    let pkg_name = name.unwrap_or_else(|| {
        project_dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("orbita-web")
            .to_string()
    });

    let mut created = Vec::new();

    write_if_missing(
        &project_dir.join("DEPLOY.md"),
        DEPLOY_CHECKLIST,
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join(".gitignore"),
        ".ob/\ndist/\n.env\nconfig.local.toml\nstorage/*.db\nstorage/*.db-*\nstorage/*.migrate.lock\nstorage/.app_secret\n.DS_Store\n",
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("ob.toml"),
        &format!(
            r#"[package]
name = "{pkg_name}"
version = "0.1.0"
entry = "src/main.tyl"

[project]
orbita = "{orbita_pin}"

[dependencies]

[permissions]
read  = ["."]
write = ["storage", "public"]
env   = ["APP_ENV", "APP_SECRET", "APP_URL", "HOST", "PORT", "DATABASE_URL", "ORBITA_DB", "CACHE_DRIVER", "REDIS_URL"]

[scripts]
dev = "ob run --watch src/main.tyl"
start = "ob run src/main.tyl"
compile = "ob build src/main.tyl --compile --embed 'public/**' -o dist/{pkg_name}"
test = "ob test"

[embed]
include = ["public/**"]
"#
        ),
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("config.toml"),
        include_str!("../../templates/init_web_project/config.toml"),
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("config.local.example.toml"),
        include_str!("../../templates/init_web_project/config.local.example.toml"),
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("config.test.toml"),
        include_str!("../../templates/init_web_project/config.test.toml"),
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("src/app.tyl"),
        include_str!("../../templates/init_web_project/src/app.tyl"),
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("src/main.tyl"),
        include_str!("../../templates/init_web_project/src/main.tyl"),
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("public/styles.css"),
        include_str!("../../templates/init_web_project/public/styles.css"),
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("src/apps/home/routes/_layout.tyl"),
        include_str!("../../templates/init_web_project/src/apps/home/routes/_layout.tyl"),
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("src/apps/home/routes/_layout.html"),
        &format!(
            r#"<html lang="en">
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1" />
    <meta name="csrf-token" content="{{{{ ctx.csrf_token }}}}" />
    <title>{pkg_name}</title>
    <link rel="stylesheet" href="{{{{ asset('styles.css') }}}}" />
  </head>
  <body>
    <main class="container">
      @if (flash and flash.success) {{
        <div class="flash-success">{{{{ flash.success }}}}</div>
      }}
      <slot />
    </main>
  </body>
</html>
"#
        ),
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("src/apps/home/routes/_404.html"),
        include_str!("../../templates/init_web_project/src/apps/home/routes/_404.html"),
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("src/apps/home/routes/index.tyl"),
        &format!(
            r#"return {{
    load = function()
        return {{
            title = "Welcome to {pkg_name}",
            subtitle = "Built with the Orbita meta-framework",
        }}
    end,
}}
"#
        ),
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("src/apps/home/routes/index.html"),
        include_str!("../../templates/init_web_project/src/apps/home/routes/index.html"),
        &mut created,
    )?;

    for ext in ["tyl", "html"] {
        let body = if ext == "tyl" {
            include_str!("../../templates/init_web_project/src/apps/home/routes/live.tyl")
        } else {
            include_str!("../../templates/init_web_project/src/apps/home/routes/live.html")
        };
        write_if_missing(
            &project_dir.join(format!("src/apps/home/routes/live.{ext}")),
            body,
            &mut created,
        )?;
    }

    write_if_missing(
        &project_dir.join("src/apps/home/home_test.tyl"),
        include_str!("../../templates/init_web_project/src/apps/home/home_test.tyl"),
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("AGENTS.md"),
        &format!(
            r#"# {pkg_name} — Orbita Project Guide for AI Agents

This project runs on **Orbita (`ob`)**, an all-in-one Luau/TypeLua runtime written in Rust (Tokio + Hyper + Luau JIT + SQLite WAL).

## Commands
- Dev server (hot reload): `ob run --watch --allow-net=127.0.0.1:3000 --allow-read=. --allow-write=. --allow-env=PORT,ORBITA_DB src/main.tyl`
- Run tests: `ob test --allow-read=. --allow-write=. --allow-env=ORBITA_DB`
- Format & Lint: `ob fmt` / `ob lint`
- Single-binary build: `ob build src/main.tyl --compile --embed 'public/**' -o dist/{pkg_name}`

## Project Layout
- `ob.toml`: Package manifest, scripts, and `[embed]` assets.
- `config.toml`: Runtime configuration (`[server]`, `[database]`, `[mongo]`, `[storage]`, `[mail]`).
- `src/app.tyl`: `create_app()` builds the router (middleware, mounts); tests create the app from it.
- `src/main.tyl`: Entry point, serves `create_app()` with `ob:http`.
- `src/apps/<feature>/`: Modular feature apps (`model.tyl`, `routes/*.tyl`, `routes/*.html`).
- `public/`: Static assets served at `/public`.
- `storage/`: Local SQLite database and local disk uploads.

## Built-in `ob:*` Standard Library
Always prefer built-in modules over external packages:
- `ob:http`, `ob:router` — HTTP server, Radix Tree routing, middleware, CSRF, rate-limit, SSE, WebSockets, `app:test_request(...)`, signed URLs.
- `ob:db`, `ob:sqlite` — SQLite WAL pool + typed query DSL.
- `ob:mongo` — MongoDB document store: collections as models, BSON filters, aggregations, indexes.
- `ob:cache` — In-memory / SQLite cache with TTL.
- `ob:queue`, `ob:cron`, `ob:workflow` — Background jobs, schedules, and Durable Workflows (`run:step`, `run:sleep`, `run:wait`) persisted in SQLite WAL.
- `ob:storage` — Unified `local` and `s3` (AWS S3 / R2 / MinIO) disks + `storage.fake()`.
- `ob:mail` — SMTP (Mailtrap/Mailpit/SES), Resend, `log`, `fake` + `.html` template rendering.
- `ob:broadcast` — Realtime `public:`, `private:`, and `presence:` channels over WebSocket/SSE.
- `ob:context`, `ob:feature`, `ob:log` — Scoped request/job context (auto-injected into structured JSON logs) and feature flags.
- `ob:crypto`, `ob:json`, `ob:env`, `ob:fs`, `ob:path`, `ob:config`, `ob:html`, `ob:embed`, `ob:process`.

## Conventions
- Use Luau gradual typing (`: string`, `: number`, `{{ id: number }}`) in `.tyl` files.
- Prefer `app:test_request("POST", "/path", {{ json = ... }})` with `queue.fake()`, `mail.fake()`, `storage.fake()`, and `broadcast.fake()` in `*_test.tyl` files instead of binding real TCP ports.
- Always declare explicit `--allow-*` permissions when running scripts.
- See `.agents/skills/orbita/SKILL.md` for idiomatic code patterns.
"#
        ),
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join(".agents/skills/orbita/SKILL.md"),
        include_str!("../../templates/init_web_project/.agents/skills/orbita/SKILL.md"),
        &mut created,
    )?;

    kit::write_project_kit(project_dir, &pkg_name, kit::KitKind::Web, &mut created)?;
    Ok(created)
}

/// Initializes a lean REST API project (`ob init --api`, like `rails new --api`):
/// no `public/`, no `.html` and no form CSRF; it already ships with `ob:router`, CORS,
/// Security Headers, Rate Limit, `ob:db`, JWT (`ob:auth`), `/api/health`, `/api/v1/items` and an in-process test.
pub fn init_api_project(project_dir: &Path, name: Option<String>) -> Result<Vec<PathBuf>> {
    let orbita_pin = crate::toolchain::default_pin();
    let pkg_name = name.unwrap_or_else(|| {
        project_dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("orbita-api")
            .to_string()
    });

    let mut created = Vec::new();

    write_if_missing(
        &project_dir.join("DEPLOY.md"),
        DEPLOY_CHECKLIST,
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join(".gitignore"),
        ".ob/\ndist/\n.env\nconfig.local.toml\nstorage/*.db\nstorage/*.db-*\nstorage/*.migrate.lock\nstorage/.app_secret\n.DS_Store\n",
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("ob.toml"),
        &format!(
            r#"[package]
name = "{pkg_name}"
version = "0.1.0"
entry = "src/main.tyl"

[project]
orbita = "{orbita_pin}"

[dependencies]

[permissions]
read  = ["."]
write = ["storage"]
env   = ["*"]

[scripts]
dev = "ob run --watch src/main.tyl"
test = "ob test"
compile = "ob build src/main.tyl --compile -o dist/{pkg_name}"

[embed]
include = ["src/**", "migrations/**"]
"#
        ),
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("config.toml"),
        include_str!("../../templates/init_api_project/config.toml"),
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("config.local.example.toml"),
        include_str!("../../templates/init_api_project/config.local.example.toml"),
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("config.test.toml"),
        include_str!("../../templates/init_api_project/config.test.toml"),
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("src/apps/items/model.tyl"),
        include_str!("../../templates/init_api_project/src/apps/items/model.tyl"),
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("src/apps/items/routes.tyl"),
        include_str!("../../templates/init_api_project/src/apps/items/routes.tyl"),
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("src/app.tyl"),
        include_str!("../../templates/init_api_project/src/app.tyl"),
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("src/main.tyl"),
        include_str!("../../templates/init_api_project/src/main.tyl"),
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("src/apps/items/items_test.tyl"),
        include_str!("../../templates/init_api_project/src/apps/items/items_test.tyl"),
        &mut created,
    )?;

    kit::write_project_kit(project_dir, &pkg_name, kit::KitKind::Api, &mut created)?;
    Ok(created)
}

/// Initializes a standalone CLI tool project (`ob init --cli`):
/// `ob.toml`, `src/main.tyl` with `ob:cli` (subcommands, table, box, flags),
/// `src/commands/status.tyl` and an automated test, ready to compile into a single binary.
pub fn init_cli_project(project_dir: &Path, name: Option<String>) -> Result<Vec<PathBuf>> {
    let orbita_pin = crate::toolchain::default_pin();
    let pkg_name = name.unwrap_or_else(|| {
        project_dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("orbita-cli")
            .to_string()
    });

    let mut created = Vec::new();

    write_if_missing(
        &project_dir.join("DEPLOY.md"),
        DEPLOY_CHECKLIST,
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join(".gitignore"),
        ".ob/\ndist/\n.DS_Store\n",
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("ob.toml"),
        &format!(
            r#"[package]
name = "{pkg_name}"
version = "0.1.0"
entry = "src/main.tyl"

[project]
orbita = "{orbita_pin}"

[dependencies]

[scripts]
dev = "ob run --allow-read=. src/main.tyl -- --help"
test = "ob test --allow-read=."
build = "ob build src/main.tyl --compile --allow-read=. -o dist/{pkg_name}"
"#
        ),
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("src/commands/greet.tyl"),
        include_str!("../../templates/init_cli_project/src/commands/greet.tyl"),
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("src/main.tyl"),
        &format!(
            r#"local cli = require("ob:cli")
local greet_cmd = require("@src/commands/greet")

local app = cli.new("{pkg_name}", "0.1.0", "Standalone CLI built with Orbita & TypeLua")

app:command("greet", "Print a styled greeting in the terminal", {{
    {{ name = "name", flag = "--name", short = "-n", type = "string", description = "Name to greet" }},
    {{ name = "shout", flag = "--shout", short = "-s", type = "boolean", default = false, description = "Uppercase output" }},
}}, greet_cmd)

app:run()
"#
        ),
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("src/cli_test.tyl"),
        include_str!("../../templates/init_cli_project/src/cli_test.tyl"),
        &mut created,
    )?;

    Ok(created)
}
