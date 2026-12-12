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
        &project_dir.join("DEPLOY.md"),
        DEPLOY_CHECKLIST,
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join(".gitignore"),
        ".ob/\ndist/\n.env\nconfig.local.toml\nstorage/*.db\nstorage/*.db-*\nstorage/.app_secret\n.DS_Store\n",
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

[permissions]
read  = ["."]
write = ["storage", "public"]
net   = ["127.0.0.1:3000", "0.0.0.0:3000"]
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
        r#"[app]
env    = "${APP_ENV:development}"
secret = "${APP_SECRET:}"
url    = "${APP_URL:http://127.0.0.1:3000}"
locale = "en"

[server]
host = "${HOST:127.0.0.1}"
port = 3000

[database]
url = "${DATABASE_URL:storage/app.db}"

[cache]
driver = "${CACHE_DRIVER:memory}"
path   = "storage/cache.db"

[mail]
driver = "${MAIL_DRIVER:log}"
host   = "${MAIL_HOST:127.0.0.1}"
port   = 1025
from   = "${MAIL_FROM:noreply@orbita.local}"

[storage]
driver = "local"
root   = "storage/uploads"

[log]
level  = "${LOG_LEVEL:info}"
format = "${LOG_FORMAT:pretty}"
"#,
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("config.local.example.toml"),
        r#"# Copy to config.local.toml (gitignored) for local overrides and secrets.
# In production, prefer environment variables (APP_ENV=production, APP_SECRET=..., DATABASE_URL=...).

[app]
secret = "change-me-generate-with-openssl-rand-hex-32"

[mail]
user = ""
pass = ""
"#,
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("src/main.tyl"),
        r#"local http = require("ob:http")
local router = require("ob:router")

local app = router.new()
    :static("/public", "public")
    :use(router.security_headers())
    :use(router.csrf())
    :use(router.rate_limit({ max = 120, window = 60 }))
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
    <meta name="csrf-token" content="{{{{ ctx.csrf_token }}}}" />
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
- `config.toml`: Runtime configuration (`[server]`, `[database]`, `[mongo]`, `[storage]`, `[mail]`).
- `src/main.tyl`: Entry point wiring `ob:router` and `ob:http`.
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
        bail!(
            "formato inválido '{spec}': use '<app>/<rota>' (ex: 'tasks/archive' ou 'tasks/[id]')"
        );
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

/// Gera um módulo de autenticação completo (`ob g auth` — estilo Rails 8 / Laravel Breeze):
/// `src/apps/auth/{model.tyl, middleware.tyl, routes/login.tyl+.html, routes/register.tyl+.html, routes/logout.tyl}`
/// usando Argon2id (`ob:crypto`), signed cookies (`ob:auth`) e `ob:cache`.
pub fn generate_auth(project_dir: &Path) -> Result<Vec<PathBuf>> {
    let mut created = Vec::new();
    let auth_dir = project_dir.join("src/apps/auth");
    let routes_dir = auth_dir.join("routes");

    write_if_missing(
        &auth_dir.join("model.tyl"),
        r#"local db = require("ob:db")
local conn = db.default()

local Users = conn:table("users", {
    id = db.integer():primary_key():auto_increment(),
    name = db.text():not_null(),
    email = db.text():not_null():unique(),
    password_hash = db.text():not_null(),
    created_at = db.datetime():default_now(),
})

conn:create_tables(Users)

return Users
"#,
        &mut created,
    )?;

    write_if_missing(
        &auth_dir.join("middleware.tyl"),
        r#"local auth = require("ob:auth")
local cache = require("ob:cache")
local crypto = require("ob:crypto")
local Users = require("./model")

local M = {}

function M.login(ctx, user_id)
    local sid = crypto.random_hex(32)
    cache.set("session:" .. sid, { user_id = user_id }, 86400)
    local signed = auth.sign_value(sid)
    ctx:set_cookie("ob_sid", signed, {
        http_only = true,
        same_site = "Lax",
        path = "/",
    })
end

function M.logout(ctx)
    local raw = ctx.cookies["ob_sid"]
    local sid = raw and auth.verify_value(raw)
    if sid then
        cache.delete("session:" .. sid)
    end
    ctx:clear_cookie("ob_sid")
end

function M.attach_user()
    return function(ctx, next)
        local raw = ctx.cookies["ob_sid"]
        local sid = raw and auth.verify_value(raw)
        local sess = sid and cache.get("session:" .. sid)
        if sess and sess.user_id then
            ctx.user = Users:find(sess.user_id)
        end
        return next()
    end
end

function M.require_auth()
    return function(ctx, next)
        if not ctx.user then
            if string.sub(ctx.path, 1, 5) == "/api/" then
                return ctx:json({ error = "Unauthorized" }, 401)
            end
            ctx:flash("error", "Please sign in to continue.")
            return ctx:redirect("/auth/login", 303)
        end
        return next()
    end
end

return M
"#,
        &mut created,
    )?;

    write_if_missing(
        &routes_dir.join("login.tyl"),
        r#"local crypto = require("ob:crypto")
local Users = require("@src/apps/auth/model")
local session = require("@src/apps/auth/middleware")

return {
    load = function(ctx)
        if ctx.user then
            return ctx:redirect("/", 303)
        end
        return {}
    end,

    action = function(ctx)
        local data, errs = ctx:validate({
            email = "required|email",
            password = "required|min:6",
        })
        if errs then
            ctx:flash("error", "Invalid credentials.")
            return ctx:redirect("/auth/login", 303)
        end

        local user = Users:find_by({ email = string.lower(data.email) })
        if not user or not crypto.verify_password(data.password, user.password_hash) then
            ctx:flash("error", "Invalid email or password.")
            return ctx:redirect("/auth/login", 303)
        end

        session.login(ctx, user.id)
        ctx:flash("success", "Welcome back, " .. user.name .. "!")
        return ctx:redirect("/", 303)
    end,
}
"#,
        &mut created,
    )?;

    write_if_missing(
        &routes_dir.join("login.html"),
        r#"<section class="auth-card">
  <h1>Sign In</h1>
  <form method="POST" action="/auth/login">
    <input type="hidden" name="_csrf" :value="csrf_token" />
    <label>Email <input type="email" name="email" required /></label>
    <label>Password <input type="password" name="password" required minlength="6" /></label>
    <button type="submit">Sign In</button>
  </form>
  <p>No account yet? <a href="/auth/register">Create one</a></p>
</section>
"#,
        &mut created,
    )?;

    write_if_missing(
        &routes_dir.join("register.tyl"),
        r#"local crypto = require("ob:crypto")
local Users = require("@src/apps/auth/model")
local session = require("@src/apps/auth/middleware")

return {
    load = function(ctx)
        return {}
    end,

    action = function(ctx)
        local data, errs = ctx:validate({
            name = "required|min:2|max:80",
            email = "required|email",
            password = "required|min:6",
        })
        if errs then
            ctx:flash("error", "Please fill in all fields (password min 6 chars).")
            return ctx:redirect("/auth/register", 303)
        end

        local email = string.lower(data.email)
        if Users:find_by({ email = email }) then
            ctx:flash("error", "Email already registered.")
            return ctx:redirect("/auth/register", 303)
        end

        local user = Users:create({
            name = data.name,
            email = email,
            password_hash = crypto.hash_password(data.password),
        })
        session.login(ctx, user.id)
        ctx:flash("success", "Account created!")
        return ctx:redirect("/", 303)
    end,
}
"#,
        &mut created,
    )?;

    write_if_missing(
        &routes_dir.join("register.html"),
        r#"<section class="auth-card">
  <h1>Create Account</h1>
  <form method="POST" action="/auth/register">
    <input type="hidden" name="_csrf" :value="csrf_token" />
    <label>Name <input type="text" name="name" required minlength="2" /></label>
    <label>Email <input type="email" name="email" required /></label>
    <label>Password <input type="password" name="password" required minlength="6" /></label>
    <button type="submit">Register</button>
  </form>
  <p>Already registered? <a href="/auth/login">Sign In</a></p>
</section>
"#,
        &mut created,
    )?;

    write_if_missing(
        &routes_dir.join("logout.tyl"),
        r#"local session = require("@src/apps/auth/middleware")

return {
    action = function(ctx)
        session.logout(ctx)
        ctx:flash("success", "Signed out.")
        return ctx:redirect("/auth/login", 303)
    end,
}
"#,
        &mut created,
    )?;

    Ok(created)
}

/// Inicializa um projeto REST API enxuto (`ob init --api`, estilo `rails new --api`):
/// sem `public/`, sem `.html` e sem CSRF de formulário — já vem com `ob:router`, CORS,
/// Security Headers, Rate Limit, `ob:db`, JWT (`ob:auth`), `/api/health`, `/api/v1/items` e teste in-process.
pub fn init_api_project(project_dir: &Path, name: Option<String>) -> Result<Vec<PathBuf>> {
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
        ".ob/\ndist/\n.env\nconfig.local.toml\nstorage/*.db\nstorage/*.db-*\nstorage/.app_secret\n.DS_Store\n",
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

[permissions]
read  = ["."]
write = ["storage"]
net   = ["*"]
env   = ["*"]

[scripts]
dev = "ob run --watch src/main.tyl"
test = "ob test"

[embed]
include = ["src/**", "migrations/**"]
"#
        ),
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("config.toml"),
        r#"[app]
env    = "${APP_ENV:development}"
secret = "${APP_SECRET:}"
url    = "${APP_URL:http://127.0.0.1:3000}"

[server]
host = "${HOST:127.0.0.1}"
port = 3000

[database]
url = "${DATABASE_URL:storage/app.db}"

[cache]
driver = "${CACHE_DRIVER:memory}"
path   = "storage/cache.db"

[mail]
driver = "${MAIL_DRIVER:log}"
host   = "${MAIL_HOST:127.0.0.1}"
port   = 1025
from   = "${MAIL_FROM:noreply@orbita.local}"

[log]
level  = "${LOG_LEVEL:info}"
format = "${LOG_FORMAT:json}"
"#,
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("config.local.example.toml"),
        r#"# Copy to config.local.toml (gitignored) for local overrides and secrets.

[app]
secret = "change-me-generate-with-openssl-rand-hex-32"
"#,
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("src/apps/items/model.tyl"),
        r#"local db = require("ob:db")
local conn = db.default()

local Items = conn:table("items", {
    id = db.integer():primary_key():auto_increment(),
    name = db.text():not_null(),
    price = db.real():default(0),
    created_at = db.datetime():default_now(),
})

conn:create_tables(Items)

return Items
"#,
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("src/apps/items/routes.tyl"),
        r#"local Items = require("./model")

return function(app)
    app:get("/api/v1/items", function(ctx)
        return ctx:json({ items = Items:order_by("id DESC"):all() })
    end)

    app:get("/api/v1/items/:id", function(ctx)
        local item = Items:find(ctx.params.id)
        if not item then
            return ctx:json({ error = "Item not found" }, 404)
        end
        return ctx:json({ item = item })
    end)

    app:post("/api/v1/items", function(ctx)
        local data, errs = ctx:validate({
            name = "required|min:2|max:120",
        })
        if errs then
            return ctx:json({ errors = errs }, 422)
        end
        local item = Items:create({
            name = data.name,
            price = tonumber(data.price) or 0,
        })
        return ctx:json({ item = item }, 201)
    end)

    app:delete("/api/v1/items/:id", function(ctx)
        Items:destroy(ctx.params.id)
        return ctx:json({ deleted = true })
    end)
end
"#,
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("src/app.tyl"),
        r#"local router = require("ob:router")
local auth = require("ob:auth")
local register_items = require("./apps/items/routes")

local function create_app()
    local app = router.new()
        :use(router.security_headers())
        :use(router.cors({ origin = "*" }))
        :use(router.rate_limit({ max = 120, window = 60 }))

    app:get("/api/health", function(ctx)
        return ctx:json({ ok = true, service = "orbita-api" })
    end)

    -- Example JWT token endpoint (HS256 via ob:auth)
    app:post("/api/v1/token", function(ctx)
        local body = ctx:json_body() or {}
        local sub = body.subject or "guest"
        local token = auth.jwt_sign({ sub = sub, role = "api" }, nil, { ttl = 3600 })
        return ctx:json({ token = token, token_type = "Bearer" })
    end)

    register_items(app)

    return app
end

return create_app
"#,
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("src/main.tyl"),
        r#"local http = require("ob:http")
local create_app = require("./app")

local app = create_app()
http.serve(app:handler())
"#,
        &mut created,
    )?;

    write_if_missing(
        &project_dir.join("src/apps/items/items_test.tyl"),
        r#"local create_app = require("@src/app")

describe("API /api/v1/items", function()
    test("GET /api/health returns 200 ok", function()
        local app = create_app()
        local res = app:handle({ method = "GET", path = "/api/health", headers = {} })
        expect(res.status).to_be(200)
    end)

    test("POST + GET /api/v1/items creates and lists items", function()
        local app = create_app()
        local created = app:handle({
            method = "POST",
            path = "/api/v1/items",
            headers = { ["content-type"] = "application/json" },
            body = '{"name":"Orbita Pro","price":49.9}',
        })
        expect(created.status).to_be(201)

        local list = app:handle({ method = "GET", path = "/api/v1/items", headers = {} })
        expect(list.status).to_be(200)
    end)
end)
"#,
        &mut created,
    )?;

    Ok(created)
}

/// Inicializa um projeto de ferramenta CLI standalone (`ob init --cli`):
/// `ob.toml`, `src/main.tyl` com `ob:cli` (subcomandos, tabela, box, flags),
/// `src/commands/status.tyl` e teste automatizado pronto para compilar em binário único.
pub fn init_cli_project(project_dir: &Path, name: Option<String>) -> Result<Vec<PathBuf>> {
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
        r#"return function(args, io)
    local target = args._[1] or args.name or "world"
    io.title("Greeting")
    io.box("Orbita CLI", "Hello, " .. target .. "!\nPowered by TypeLua + ob:cli.")
    io.table({ "Key", "Value" }, {
        { "Target", target },
        { "Shout", tostring(args.shout) },
    })
    if args.shout then
        io.success(string.upper("HELLO " .. target .. "!"))
    else
        io.success("Completed cleanly.")
    end
end
"#,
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
        r#"local cli = require("ob:cli")

describe("CLI commands", function()
    test("parses flags and runs subcommand", function()
        local app = cli.new("demo", "0.1.0")
        local ran = false
        app:command("ping", "Ping check", {
            { name = "count", flag = "--count", type = "number", default = 1 },
        }, function(args)
            ran = args.count == 3
        end)
        app:run({ "ping", "--count=3" })
        expect(ran).to_be(true)
    end)
end)
"#,
        &mut created,
    )?;

    Ok(created)
}

/// Gera um comando customizado estilo Laravel Artisan em `src/commands/<name>.tyl`.
pub fn generate_command(project_dir: &Path, raw_name: &str) -> Result<PathBuf> {
    let clean = raw_name
        .trim()
        .to_ascii_lowercase()
        .replace([':', '-', ' '], "_");
    let ident = sanitize_ident(&clean)?;
    let cmd_dir = project_dir.join("src/commands");
    fs::create_dir_all(&cmd_dir)?;
    let path = cmd_dir.join(format!("{ident}.tyl"));
    let mut created = Vec::new();
    write_if_missing(
        &path,
        &format!(
            r#"-- Custom Orbita Command: {raw_name}
-- Run with: ob cmd {ident} [--dry-run]
local cli = require("ob:cli")

local app = cli.new("{ident}", "1.0.0", "Custom project command '{raw_name}'")

app:command("run", "Execute {raw_name}", {{
    {{ name = "dry_run", flag = "--dry-run", type = "boolean", default = false, description = "Preview without applying changes" }},
}}, function(args, io)
    io.title("Command: {raw_name}")
    if args.dry_run then
        io.warn("Dry-run mode enabled.")
    else
        io.success("Command '{raw_name}' executed successfully!")
    end
end)

-- Forward ob.args directly into the 'run' handler
local forwarded = {{ "run" }}
for _, a in ipairs(ob.args or {{}}) do
    table.insert(forwarded, a)
end
app:run(forwarded)
"#
        ),
        &mut created,
    )?;
    Ok(path)
}

fn sanitize_ident(raw: &str) -> Result<String> {
    let s = raw.trim().to_ascii_lowercase().replace('-', "_");
    if s.is_empty() || !s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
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
    fs::write(path, content).with_context(|| format!("failed to write '{}'", path.display()))?;
    created.push(path.to_path_buf());
    Ok(())
}

/// Production checklist emitted by every scaffold (`ob init`).
const DEPLOY_CHECKLIST: &str = "# Production checklist

Before you deploy, confirm each item:

- [ ] `APP_ENV=production` is set (otherwise stack traces and `/__orbita/debug` stay on).
- [ ] `APP_SECRET` is a strong random value (`openssl rand -hex 32`), set through the
      environment, never committed. Rotating it invalidates sessions and signed URLs.
- [ ] TLS terminates in front of the app (reverse proxy or platform). Cookies are `Secure`.
- [ ] `router.security_headers()` is registered (web scaffold: already on).
- [ ] `router.csrf()` is on for browser apps; only `Authorization: Bearer` APIs are exempt.
- [ ] `router.cors({ origins = { ... } })` lists exact origins, not `*`, when credentials are used.
- [ ] `router.rate_limit(...)` is on; set `trust_proxy = true` ONLY behind a proxy you control.
- [ ] Database URLs use `sslmode=verify-full` (PostgreSQL) or `tls=true` (MongoDB).
- [ ] The `[permissions]` allowlist in `ob.toml` is as narrow as possible (no blanket `--allow-net`).
- [ ] `.env`, `config.local.toml` and `storage/.app_secret` are not in version control.
- [ ] Dependencies are up to date (`cargo audit` on the runtime you deploy).
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_app_route_and_component() {
        let tmp = std::env::temp_dir().join(format!("orbita_gen_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let app_files = generate_app(&tmp, "billing").unwrap();
        assert_eq!(app_files.len(), 4);
        assert!(tmp.join("src/apps/billing/routes/index.tyl").is_file());
        assert!(tmp.join("src/apps/billing/routes/index.html").is_file());

        let route_files = generate_route(&tmp, "billing/invoices/[id]").unwrap();
        assert_eq!(route_files.len(), 2);
        assert!(
            tmp.join("src/apps/billing/routes/invoices/[id].tyl")
                .is_file()
        );
        assert!(
            tmp.join("src/apps/billing/routes/invoices/[id].html")
                .is_file()
        );

        let comp_files = generate_component(&tmp, "billing/status_badge").unwrap();
        assert_eq!(comp_files.len(), 3);
        assert!(
            tmp.join("src/apps/billing/components/status_badge/status_badge.tyl")
                .is_file()
        );
        assert!(
            tmp.join("src/apps/billing/components/status_badge/status_badge.html")
                .is_file()
        );
        assert!(
            tmp.join("src/apps/billing/components/status_badge/status_badge.css")
                .is_file()
        );

        let auth_files = generate_auth(&tmp).unwrap();
        assert_eq!(auth_files.len(), 7);
        assert!(tmp.join("src/apps/auth/middleware.tyl").is_file());

        let api_dir = tmp.join("my_api");
        let api_files = init_api_project(&api_dir, Some("my-api".into())).unwrap();
        assert_eq!(api_files.len(), 10);
        assert!(api_dir.join("config.local.example.toml").is_file());
        assert!(api_dir.join("src/app.tyl").is_file());
        assert!(api_dir.join("src/apps/items/routes.tyl").is_file());
        assert!(!api_dir.join("public").exists());

        let _ = fs::remove_dir_all(&tmp);
    }
}
