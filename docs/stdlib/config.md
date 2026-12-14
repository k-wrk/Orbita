# Configuration & Profiles (`ob:config`)

## Introduction

Modern applications run in multiple environments — your local laptop, CI test runners, staging, and production — and need a clean, predictable way to manage settings without ever leaking secrets into Git.

**Orbita** uses a **100% TOML, Spring Boot–inspired configuration system** with environment profiles, `${ENV_VAR:default}` placeholder interpolation, optional `.env` auto-loading, and strict 12-Factor environment variable precedence.

---

## `ob.toml` vs. `config.toml` vs. `config.local.toml`

Orbita keeps project metadata cleanly separated from runtime configuration and local secrets:

| File | Committed to Git? | Purpose |
| :--- | :--- | :--- |
| **`ob.toml`** | **Yes** | Project manifest (like `Cargo.toml` / `composer.json`): `[package]`, `[dependencies]`, `[scripts]`, `[paths]`, `[permissions]`, `[embed]`. |
| **`config.toml`** | **Yes** | Base runtime configuration for all environments (`[app]`, `[server]`, `[database]`, `[cache]`, `[mail]`, `[storage]`, `[log]`), using `${ENV_VAR:default}` for secrets. |
| **`config.<profile>.toml`** | **Yes** *(optional)* | Environment-specific overrides (e.g., `config.dev.toml`, `config.prod.toml`, `config.test.toml`), automatically activated by `APP_ENV` / `ORBITA_ENV`. |
| **`config.local.toml`** | **No** (`.gitignore`) | Developer-local overrides and secrets on your machine. Ship **`config.local.example.toml`** in Git as a template. |
| **`.env`** | **No** (`.gitignore`) | *Optional.* If present in the project root, automatically loaded for any variable not already defined in the OS environment. |

---

## Precedence Order (Highest to Lowest)

When `ob:config` (or any built-in module like `ob:db`, `ob:cache`, `ob:auth`) loads configuration, values are resolved in this exact order:

1. **OS / Container Environment Variables** (`APP_ENV`, `APP_SECRET`, `HOST`, `PORT`, `DATABASE_URL`, `CACHE_DRIVER`, `REDIS_URL`, `MAIL_*`, `LOG_*`) — *highest priority, ideal for Docker, Kubernetes, Fly.io, and Railway.*
2. **`.env` file (optional, if present)** — *automatically loaded for any variable not already defined by the OS. Feeds both `${ENV_VAR:default}` placeholders in TOML and `ob:env` (`env.get()`).*
3. **`config.local.toml`** — *gitignored local TOML overrides & dev secrets.*
4. **`config.<profile>.toml`** — *profile file matching `APP_ENV` (accepts both short and full names: `dev`/`development`, `prod`/`production`, `test`).*
5. **`config.toml`** — *base configuration with `${ENV_VAR:default}` interpolation.*
6. **Built-in Orbita defaults** — *sensible zero-config defaults (`127.0.0.1:3000`, `storage/app.db`, `memory` cache, `log` mail driver).*

!!! tip "TOML-first, `.env`-compatible"
    You never *have* to create a `.env` file — `config.local.toml` handles local secrets cleanly in pure TOML. However, if your team or Docker Compose setup already uses `.env`, Orbita picks it up automatically without ever overwriting real OS environment variables.

---

## Full `config.toml` Reference

Every `ob init --web` and `ob init --api` project generates a complete `config.toml` out of the box:

```toml
# config.toml (committed to Git — no raw secrets!)
[app]
env      = "${APP_ENV:development}"
secret   = "${APP_SECRET:}"
url      = "${APP_URL:http://127.0.0.1:3000}"
locale   = "pt-BR"
timezone = "UTC"

[server]
host           = "${HOST:127.0.0.1}"
port           = 3000
tls_cert       = ""                      # optional PEM certificate chain for native HTTPS
tls_key        = ""                      # optional PEM private key for native HTTPS
acme_domain    = ""                      # optional domain for /.well-known/acme-challenge/*
acme_email     = ""                      # optional contact email for ACME automation
acme_cache_dir = ""                      # directory serving ACME HTTP-01 challenge files

[admin]
theme  = "auto"                          # auto | silk | sunset
accent = ""                              # optional CSS color for --orb-accent (e.g. "#2563eb")
title  = ""                              # optional Admin UI heading

[database]
url = "${DATABASE_URL:storage/app.db}"

[cache]
driver      = "${CACHE_DRIVER:memory}"   # memory | sqlite | redis
path        = "storage/cache.db"
url         = "${REDIS_URL:redis://127.0.0.1/}"
max_entries = 10000

[queue]
driver = "database"                      # database | redis | sqs | rabbitmq | sync | a custom driver
store  = ""                              # database | redis (locks and counters for sqs / rabbitmq)
# keep_done / keep_failed, redis_url, sqs_region, sqs_endpoint, prefix, amqp_url, driver_module:
# see the ob:queue page

[mail]
driver = "${MAIL_DRIVER:log}"            # log | smtp
host   = "${MAIL_HOST:127.0.0.1}"
port   = 1025
user   = "${MAIL_USER:}"
pass   = "${MAIL_PASS:}"
from   = "${MAIL_FROM:noreply@orbita.local}"

[storage]
driver = "local"                         # local | s3
root   = "storage/uploads"
bucket = "${S3_BUCKET:}"
region = "${S3_REGION:}"

[log]
level  = "${LOG_LEVEL:info}"             # debug | info | warn | error
format = "${LOG_FORMAT:pretty}"          # pretty | json
```

### Placeholder Interpolation (`${ENV_VAR:default}`)
Any string value in `config.toml`, `config.<profile>.toml`, or `config.local.toml` supports Spring Boot-style placeholders:

- `${DATABASE_URL:storage/app.db}` → uses `DATABASE_URL` if set and non-empty; otherwise falls back to `storage/app.db`.
- `${APP_SECRET}` → uses `APP_SECRET` if set; otherwise resolves to `""`.

---

## Working with Environment Profiles

Create optional profile files next to `config.toml` to override only the keys that differ per environment:

```toml
# config.prod.toml (loaded automatically when APP_ENV=production or APP_ENV=prod)
[cache]
driver = "sqlite"
path   = "storage/cache.db"

[log]
level  = "info"
format = "json"
```

```toml
# config.test.toml (loaded when APP_ENV=test)
[database]
url = ":memory:"

[mail]
driver = "log"
```

```toml
# config.local.toml (gitignored — copied from config.local.example.toml)
[app]
secret = "my-local-dev-secret-key"

[mail]
user = "sandbox-user"
pass = "sandbox-pass"
```

!!! tip "Deep Merging"
    Profile and local files **deep-merge** with `config.toml`. You only need to specify the keys you want to override — all other sections and defaults remain intact.

---

## Validation & `ob config show`

Orbita checks your config files before it starts the app (`ob run`, `ob test`, `ob routes`,
`ob db ...`, `ob console`, `ob cmd`). It stops, listing every problem, when it finds:

- an **unknown key inside a built-in section**: `[mail] hots = "..."` is rejected with
  `unknown key `hots` in [mail] (did you mean `host`?)`;
- a **value of the wrong type**: `[server] port = "abc"`;
- a **file that is not valid TOML**.

Your own sections (`[features]`, `[billing]`, read with `config.get`) are always allowed. A custom
section whose name is one typo away from a built-in one (`[databse]`) only produces a warning.
Before this check, a mistake like these fell back to defaults without a word.

`ob doctor` reports the same problems in its `config schema` line instead of refusing to run.

To see what the application will actually use:

```bash
ob config show           # TOML
ob config show --json    # for scripts
```

```toml
# Orbita resolved configuration (APP_ENV=development). Secrets are masked.

[app]
env = "development"
secret = "***"

[database]
path = "postgres://db.internal:5432/app"
```

The output is the merge of `config.toml`, the active profile and `config.local.toml`, with
`${VAR:default}` placeholders filled in and environment overrides (`HOST`, `PORT`, `DATABASE_URL`, ...)
applied, so it matches what `ob:config` returns at runtime. Values under keys containing `secret`,
`pass`, `token`, `key` or `credential` are shown as `***`, and credentials inside URLs are removed.

---

## Reading Configuration in TypeLua (`ob:config`)

Import `ob:config` anywhere in your routes, services, or CLI commands:

```lua
local config = require("ob:config")

-- Typed section helpers
local app_cfg  = config.app()       -- { env, url, locale, timezone }
local srv      = config.server()    -- { host, port }
local db_cfg   = config.database()  -- { path, url }
local cache_cfg = config.cache()    -- { driver, path, url, max_entries }
local mail_cfg = config.mail()      -- { driver, host, port, user, from }
local st_cfg   = config.storage()   -- { driver, root, bucket, region }
local log_cfg  = config.log()       -- { level, format }

-- Environment helpers
print(config.env())                 --> "development" | "production" | "test"
if config.is_prod() then
    print("Running in production mode")
end

-- Dot-notation lookup (works for built-in AND custom TOML sections!)
local feature_flag = config.get("features.beta_dashboard", false)
local stripe_key   = config.get("billing.stripe_key", "")

-- Full merged TOML table
local all = config.all()
```

!!! note "Secrets Stay Safe"
    Notice that `config.app()` intentionally omits `secret` and `config.mail()` omits `pass` so accidentally logging `config.app()` never prints credentials. `ob:auth` reads `[app].secret` (or `APP_SECRET`) internally in Rust.

---

## Project Permissions in `ob.toml`

Instead of repeating `--allow-read`, `--allow-write`, `--allow-net`, and `--allow-env` on every command, declare your project's default permissions once in `ob.toml`:

```toml
# ob.toml
[permissions]
read  = ["."]
write = ["storage", "public"]
net   = ["127.0.0.1:3000", "0.0.0.0:3000"]
env   = ["APP_ENV", "APP_SECRET", "DATABASE_URL", "PORT"]
# run = []
# allow_all = false
```

Whenever you run `ob run src/main.tyl`, `ob test`, `ob repl`, or `ob build --compile` without explicit permission flags, Orbita automatically applies `[permissions]` from `ob.toml`. Passing any explicit CLI flag (such as `-A` or `--allow-read=src`) overrides `[permissions]` for that invocation.
