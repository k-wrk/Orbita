# Project Manifest (`ob.toml`)

## Introduction

Every Orbita project has a single manifest file at its root: **`ob.toml`**. Like `Cargo.toml` in Rust or `composer.json` in PHP, `ob.toml` is **always committed to Git** and declares everything Orbita needs to build, run, test, and package your project:

- **`[package]`** — Project metadata and entry point.
- **`[dependencies]`** — Third-party TypeLua packages resolved from GitHub and locked in `ob.lock`.
- **`[paths]`** — Clean module import aliases (`@auth`, `@issues`) in addition to the built-in `@src/`.
- **`[permissions]`** — Default capability-based sandbox permissions for `ob run`, `ob test`, and `ob build --compile`.
- **`[scripts]`** — Custom project task shortcuts (`ob run dev`, `ob run test`, `ob run compile`).
- **`[embed]`** — Static directories bundled directly into standalone executables.

!!! note "`ob.toml` vs. `config.toml`"
    Keep **build & project metadata** in `ob.toml` and **runtime settings & environment profiles** (`[app]`, `[server]`, `[database]`, `[cache]`, `[mail]`) in `config.toml` / `config.local.toml`. Never put secrets like `APP_SECRET` in `ob.toml`. See **[Configuration & Profiles](../stdlib/config.md)**.

---

## Complete `ob.toml` Example

```toml
[package]
name        = "orbita-desk"
version     = "0.1.0"
description = "Internal issue tracker built with Orbita"
license     = "MIT"
entry       = "src/main.tyl"

[project]
orbita = "^0.9.8"

[dependencies]
# Pinned GitHub packages (managed by `ob add` / `ob sync`)
# uuid = "github:user/lua-uuid@v1.2.0"

[paths]
# Built-in `@src` always points to `src/`
"@auth"   = "src/apps/auth"
"@issues" = "src/apps/issues"
"@shared" = "src/shared"

[permissions]
read  = ["."]
write = ["storage", "public"]
net   = ["127.0.0.1:3000", "0.0.0.0:3000"]
env   = ["APP_ENV", "APP_SECRET", "DATABASE_URL", "PORT", "CACHE_DRIVER"]
# run = []
# allow_all = false

[scripts]
dev     = "ob run --watch src/main.tyl"
start   = "ob run src/main.tyl"
test    = "ob test"
compile = "ob build src/main.tyl --compile --embed 'public/**' -o dist/orbita-desk"

[embed]
include = ["public/**", "migrations/**"]
```

---

## Section-by-Section Reference

### `[package]`
| Key | Required | Description |
| :--- | :--- | :--- |
| `name` | Yes | Project name (used as default binary name in `ob build --compile`). |
| `version` | Yes | Semantic version string (e.g. `"0.1.0"`). |
| `entry` | No | Default entry script (`"src/main.tyl"`). |
| `description` | No | Short human-readable project summary. |
| `license` | No | SPDX license identifier (e.g. `"MIT"`, `"Apache-2.0"`). |

### `[project]` — The Orbita Version
| Key | Required | Description |
| :--- | :--- | :--- |
| `orbita` | No | Version requirement of Orbita for this project, such as `"^0.9.8"`. `ob` hands the command to an installed version that satisfies it, or says how to install one. See [One Orbita version per project](../guides/versions.md). |

### `[paths]` — Module Import Aliases
Instead of writing brittle relative paths like `require("../../../auth/model")`, declare clean feature aliases under `[paths]`:

```lua
local Users = require("@auth/model")
local app   = require("@src/app") -- built-in alias, works without config!
```

### `[permissions]` — Declarative Sandbox
When `[permissions]` is present in `ob.toml`, `ob run`, `ob test`, `ob repl`, and `ob build --compile` apply these capabilities automatically — eliminating repetitive CLI flags. Use `["*"]` inside any list to allow all targets for that category, or pass explicit CLI flags (`-A`, `--allow-read=...`) to override for a single run.

When `net` is **omitted** from `[permissions]`, Orbita derives the minimal network allowlist from `config.toml` (the `[server]` bind address, network `[database]` URL, Redis `[cache]`, `[queue]` broker, and `[mail]` relay) and `ob doctor` prints the derived hosts. Setting `net = []` explicitly denies all network access; setting an explicit list replaces the derivation. For `ob build --compile`, derivation happens at build time.

### `[scripts]` — Project Shortcuts
Run any script defined in `[scripts]` with `ob run <name>`:

```bash
ob run dev      # runs `ob run --watch src/main.tyl`
ob run compile  # builds single-file executable in dist/
```

`ob tasks` lists them, with the command each one runs (`ob tasks --json` for tools):

```bash
$ ob tasks
Scripts in ob.toml (run one with `ob run <name>`):

  dev   ob run src/main.tyl --watch
  test  ob test
```

### `[embed]` — Bundled Assets
Glob patterns listed in `[embed].include` are packed directly into the binary when you run `ob build --compile`, making your compiled executable 100% self-contained.

---

**Previous:** [← Quickstart](quickstart.md) · **Next:** [TypeLua Language Guide →](../typelua/index.md)
