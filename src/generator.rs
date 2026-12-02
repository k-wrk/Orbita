use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

/// Inicializa um projeto web completo no padrão canônico do Orbita Meta-Framework
/// (`ob.toml`, `.gitignore`, `public/`, `storage/`, `src/main.tyl`, `src/config/database.tyl`, `src/apps/home/`).
pub fn init_web_project(project_dir: &Path, name: Option<String>) -> Result<Vec<PathBuf>> {
    let pkg_name = name.unwrap_or_else(|| {
        project_dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("orbita-web")
            .to_string()
    });

    let mut created = Vec::new();

    write_if_missing(
        &project_dir.join(".gitignore"),
        ".ob/\ndist/\nstorage/*.db\nstorage/*.db-*\n.DS_Store\n",
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("ob.toml"),
        &format!(
            r#"[package]
name = "{pkg_name}"
version = "0.1.0"
entry = "src/main.tyl"

[dependencies]

[scripts]
dev = "ob run --watch --allow-net=127.0.0.1:3000 --allow-read=. --allow-write=. --allow-env=PORT,ORBITA_DB src/main.tyl"
start = "ob run --allow-net=127.0.0.1:3000 --allow-read=. --allow-write=. --allow-env=PORT,ORBITA_DB src/main.tyl"
compile = "ob build src/main.tyl --compile --embed 'public/**' --allow-net=127.0.0.1:3000 --allow-read=. --allow-write=. --allow-env=PORT,ORBITA_DB -o dist/{pkg_name}"
test = "ob test --allow-env=ORBITA_DB --allow-read=."

[embed]
include = ["public/**"]
"#
        ),
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("config.toml"),
        r#"[server]
host = "127.0.0.1"
port = 3000

[database]
path = "storage/app.db"
"#,
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("src/main.tyl"),
        r#"local http = require("ob:http")
local router = require("ob:router")

local app = router.new()
    :static("/public", "public")
    :use(router.csrf())
    :mount("/", "src/apps/home/routes")

http.serve(app:handler())
"#,
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("public/styles.css"),
        r#":root {
  --blue: #2563eb;
  --text: #1e293b;
  --muted: #64748b;
  --border: #e2e8f0;
}
body {
  margin: 0;
  font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif;
  color: var(--text);
  background: #ffffff;
}
.container {
  max-width: 780px;
  margin: 48px auto;
  padding: 0 20px;
}
"#,
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("src/apps/home/routes/_layout.tyl"),
        r#"return {
    load = function()
        return { version = ob.version }
    end,
}
"#,
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("src/apps/home/routes/_layout.html"),
        &format!(
            r#"<html lang="pt-BR">
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1" />
    <title>{pkg_name}</title>
    <link rel="stylesheet" href="/public/styles.css" />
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
        r#"<html lang="pt-BR">
  <head>
    <meta charset="utf-8" />
    <title>404 — Não encontrado</title>
    <link rel="stylesheet" href="/public/styles.css" />
  </head>
  <body>
    <main class="container">
      <h1>404</h1>
      <p>Rota não encontrada: <code>{{ path }}</code></p>
      <p><a href="/">Voltar ao início</a></p>
    </main>
  </body>
</html>
"#,
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("src/apps/home/routes/index.tyl"),
        &format!(
            r#"return {{
    load = function()
        return {{
            title = "Bem-vindo ao {pkg_name}",
            subtitle = "Criado com Orbita Meta-Framework",
        }}
    end,
}}
"#
        ),
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("src/apps/home/routes/index.html"),
        r#"<h1>{{ title }}</h1>
<p>{{ subtitle }}</p>
"#,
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
- `config.toml`: Runtime configuration (`[server]`, `[database]`, `[storage]`, `[mail]`).
- `src/main.tyl`: Entry point wiring `ob:router` and `ob:http`.
- `src/apps/<feature>/`: Modular feature apps (`model.tyl`, `routes/*.tyl`, `routes/*.html`).
- `public/`: Static assets served at `/public`.
- `storage/`: Local SQLite database and local disk uploads.

## Built-in `ob:*` Standard Library
Always prefer built-in modules over external packages:
- `ob:http`, `ob:router` — HTTP server, Radix Tree routing, middleware, CSRF, rate-limit, SSE, WebSockets, `app:test_request(...)`, signed URLs.
- `ob:db`, `ob:sqlite` — SQLite WAL pool + typed query DSL.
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
        r#"---
name: orbita
description: Idiomatic patterns for building, testing, and operating Orbita (ob) full-stack Luau/TypeLua web applications.
---

# Orbita Idiomatic Patterns

## 1. Routing & Context
```lua
local router = require("ob:router")
local context = require("ob:context")
local log = require("ob:log")

local app = router.new()

app:use(function(ctx, next)
    context.add("request_id", ctx.headers["x-request-id"] or "req-" .. tostring(os.time()))
    return next()
end)

app:get("/api/health", function(ctx)
    log.info("healthcheck") -- automatically includes request_id from ob:context
    return ctx:json({ ok = true })
end)
```

## 2. Testing In-Process (Zero TCP Ports)
```lua
local queue = require("ob:queue")
local mail = require("ob:mail")

test("creates order and queues email", function()
    queue.fake()
    mail.fake()

    local res = app:test_request("POST", "/api/orders", {
        json = { item_id = 1, qty = 2 },
    })

    assert(res.status == 201)
    assert(mail.assert_sent("user@example.com"))
    queue.restore()
    mail.restore()
end)
```

## 3. Durable Workflows (`ob:workflow`)
Use `ob:workflow` for multi-step flows that must survive restarts or wait hours/days:
```lua
local wf = require("ob:workflow")

wf.define("onboarding", function(run, user)
    run:step("welcome_mail", function()
        mail.send({ to = user.email, subject = "Welcome", template = "views/welcome.html", data = user })
        return { sent = true }
    end)
    run:sleep("3d")
    run:step("checkin", function()
        mail.send({ to = user.email, subject = "How is it going?", html = "<p>Need help?</p>" })
    end)
end)
```

## 4. Storage & Mail
- Use `ob:storage` (`storage.disk("local")` or `storage.disk("s3")`) instead of raw `ob:fs` for user uploads.
- Use `ob:mail` with `MAIL_DRIVER=smtp` (works with Mailtrap, Mailpit, SES) or `MAIL_DRIVER=resend`.
- Use `ob:broadcast` for realtime updates (`public:`, `private:`, `presence:` channels).
"#,
        &mut created,
    )?;

    Ok(created)
}

/// Gera um novo App modular (estilo Django): `src/apps/<name>/`
pub fn generate_app(project_dir: &Path, raw_name: &str) -> Result<Vec<PathBuf>> {
    let name = sanitize_ident(raw_name)?;
    let app_dir = project_dir.join("src/apps").join(&name);
    let mut created = Vec::new();

    write_if_missing(
        &app_dir.join("model.tyl"),
        &format!(
            r#"-- Model do app `{name}`
local sqlite = require("ob:sqlite")

local M = {{}}

function M.items()
    return {{
        {{ id = 1, title = "Primeiro item de {name}" }},
    }}
end

return M
"#
        ),
        &mut created,
    )?;

    write_if_missing(
        &app_dir.join("routes/index.tyl"),
        &format!(
            r#"-- Rota principal do app `{name}`
local model = require("apps/{name}/model")

return {{
    load = function()
        return {{
            heading = "{name}",
            items = model.items(),
        }}
    end,
}}
"#
        ),
        &mut created,
    )?;

    write_if_missing(
        &app_dir.join("routes/index.html"),
        r#"<header class="view-header">
  <h1 class="view-title">{{ heading }}</h1>
</header>

<section>
  @for (item in items) {
    <p>{{ item.title }}</p>
  } @empty {
    <p>Nenhum item encontrado.</p>
  }
</section>
"#,
        &mut created,
    )?;

    write_if_missing(
        &app_dir.join(format!("{name}_test.tyl")),
        &format!(
            r#"local router = require("ob:router")

local app = router.new()
    :mount("/{name}", "src/apps/{name}/routes")

describe("App {name}", function()
    test("renderiza GET /{name}", function()
        local res = app:handle({{ method = "GET", path = "/{name}", query = {{}} }})
        expect(res.status).to_be(200)
        expect(string.find(res.body, "{name}") ~= nil).to_be(true)
    end)
end)
"#
        ),
        &mut created,
    )?;

    Ok(created)
}

/// Gera uma rota pareada (`.tyl` + `.html`) em `src/apps/<app>/routes/<route_path>`
/// Formato de `spec`: `<app>/<route_path>` (ex: `tasks/archive` ou `tasks/[id]`)
pub fn generate_route(project_dir: &Path, spec: &str) -> Result<Vec<PathBuf>> {
    let norm = spec.trim().trim_matches('/').replace('\\', "/");
    let Some((app_name, route_rel)) = norm.split_once('/') else {
        bail!("formato inválido '{spec}': use '<app>/<rota>' (ex: 'tasks/archive' ou 'tasks/[id]')");
    };
    let app = sanitize_ident(app_name)?;
    let route_clean = route_rel.trim_matches('/');
    if route_clean.is_empty() || route_clean.contains("..") {
        bail!("caminho de rota inválido: '{route_rel}'");
    }

    let base = project_dir
        .join("src/apps")
        .join(&app)
        .join("routes")
        .join(route_clean);
    let mut created = Vec::new();

    write_if_missing(
        &base.with_extension("tyl"),
        &format!(
            r#"-- Rota `{app}/{route_clean}`
return {{
    load = function(ctx)
        return {{
            title = "{route_clean}",
            params = ctx.params,
        }}
    end,

    action = function(ctx)
        return ctx:redirect(ctx.path, 303)
    end,
}}
"#
        ),
        &mut created,
    )?;

    write_if_missing(
        &base.with_extension("html"),
        r#"<header class="view-header">
  <h1 class="view-title">{{ title }}</h1>
</header>

<section class="panel">
  <p>Template gerado automaticamente pelo Orbita.</p>
</section>
"#,
        &mut created,
    )?;

    Ok(created)
}

/// Gera um componente separado estilo Angular (`.tyl` + `.html` + `.css`)
/// Formato de `spec`: `<app>/<component_name>` (ex: `tasks/badge`)
pub fn generate_component(project_dir: &Path, spec: &str) -> Result<Vec<PathBuf>> {
    let norm = spec.trim().trim_matches('/').replace('\\', "/");
    let Some((app_name, comp_raw)) = norm.split_once('/') else {
        bail!("formato inválido '{spec}': use '<app>/<componente>' (ex: 'tasks/badge')");
    };
    let app = sanitize_ident(app_name)?;
    let comp = sanitize_ident(comp_raw)?;

    let comp_dir = project_dir
        .join("src/apps")
        .join(&app)
        .join("components")
        .join(&comp);
    let mut created = Vec::new();

    write_if_missing(
        &comp_dir.join(format!("{comp}.tyl")),
        &format!(
            r#"-- Componente `{comp}` (pareado com {comp}.html)
local html = require("ob:html")

return function(props: {{ label: string? }})
    return html.template("apps/{app}/components/{comp}/{comp}.html", {{
        label = props.label or "{comp}",
    }})
end
"#
        ),
        &mut created,
    )?;

    write_if_missing(
        &comp_dir.join(format!("{comp}.html")),
        &format!(
            r#"<div class="ob-{comp}">
  <span>{{{{ label }}}}</span>
</div>
"#
        ),
        &mut created,
    )?;

    write_if_missing(
        &comp_dir.join(format!("{comp}.css")),
        &format!(
            r#".ob-{comp} {{
  display: inline-flex;
  align-items: center;
}}
"#
        ),
        &mut created,
    )?;

    Ok(created)
}

fn sanitize_ident(raw: &str) -> Result<String> {
    let s = raw.trim().to_ascii_lowercase().replace('-', "_");
    if s.is_empty()
        || !s
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        bail!("nome inválido '{raw}': use apenas letras, números, '_' ou '-'");
    }
    Ok(s)
}

fn write_if_missing(path: &Path, content: &str, created: &mut Vec<PathBuf>) -> Result<()> {
    if path.exists() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create directory '{}'", parent.display()))?;
    }
    fs::write(path, content)
        .with_context(|| format!("failed to write '{}'", path.display()))?;
    created.push(path.to_path_buf());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_app_route_and_component() {
        let tmp = std::env::temp_dir().join(format!(
            "orbita_gen_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let app_files = generate_app(&tmp, "billing").unwrap();
        assert_eq!(app_files.len(), 4);
        assert!(tmp.join("src/apps/billing/routes/index.tyl").is_file());
        assert!(tmp.join("src/apps/billing/routes/index.html").is_file());

        let route_files = generate_route(&tmp, "billing/invoices/[id]").unwrap();
        assert_eq!(route_files.len(), 2);
        assert!(tmp.join("src/apps/billing/routes/invoices/[id].tyl").is_file());
        assert!(tmp.join("src/apps/billing/routes/invoices/[id].html").is_file());

        let comp_files = generate_component(&tmp, "billing/status_badge").unwrap();
        assert_eq!(comp_files.len(), 3);
        assert!(tmp.join("src/apps/billing/components/status_badge/status_badge.tyl").is_file());
        assert!(tmp.join("src/apps/billing/components/status_badge/status_badge.html").is_file());
        assert!(tmp.join("src/apps/billing/components/status_badge/status_badge.css").is_file());

        let _ = fs::remove_dir_all(&tmp);
    }
}
