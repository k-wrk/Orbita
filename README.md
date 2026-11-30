<div align="center">
  <img src="docs/assets/logo.svg" alt="Orbita logo" width="88" height="88" />
  <h1>Orbita (<code>ob</code>)</h1>
  <p>
    <strong>The fast, secure, all-in-one runtime, package manager, and compiler for Lua.</strong>
  </p>
  <p>
    <em>Luau VM + Rust + Tokio • Gradual Typing (<code>.tyl</code>) • Deno-Style Permissions • Bundled SQLite • Single-File Binaries • <code>.luax</code> SSR &amp; JS Target</em>
  </p>

  <p>
    <a href="https://k-wrk.github.io/Orbita/"><img src="https://img.shields.io/badge/docs-k--wrk.github.io%2FOrbita-6366f1?style=flat-square" alt="Documentation" /></a>
    <a href="https://github.com/k-wrk/Orbita/releases/tag/v0.2.0"><img src="https://img.shields.io/badge/version-v0.2.0-f59e0b?style=flat-square" alt="Version v0.2.0" /></a>
    <a href="https://github.com/k-wrk/Orbita/actions/workflows/docs.yml"><img src="https://img.shields.io/github/actions/workflow/status/k-wrk/Orbita/docs.yml?label=docs&style=flat-square" alt="Docs Workflow" /></a>
    <img src="https://img.shields.io/badge/rust-2024%20edition-dea584?style=flat-square" alt="Rust 2024" />
    <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-22c55e?style=flat-square" alt="Apache-2.0 License" /></a>
  </p>

  <p>
    <a href="https://k-wrk.github.io/Orbita/">Documentation</a> •
    <a href="https://k-wrk.github.io/Orbita/getting-started/quickstart/">Quickstart</a> •
    <a href="https://k-wrk.github.io/Orbita/stdlib/overview/"><code>ob:*</code> Stdlib</a> •
    <a href="https://k-wrk.github.io/Orbita/fullstack/luax/">Fullstack <code>.luax</code></a> •
    <a href="https://k-wrk.github.io/Orbita/tooling/build-compile/">Single-File Binary</a>
  </p>
</div>

---

## Why Orbita?

Lua is tiny, fast, and joyful to write — but building real-world apps usually means wrestling with `LUA_PATH`, C rock compilers, missing standard libraries, and ad-hoc deployment scripts.

**Orbita (`ob`)** brings the ergonomics of **Bun**, the security model of **Deno**, the single-binary distribution of **Go**, and **Gleam**-inspired web compilation into a single Rust executable for Lua:

- **Embedded Luau VM + TypeLua (`.tyl`)** — Run standard `.lua` and gradually typed `.tyl` files at native speed with zero external runtime dependencies.
- **Secure by Default (`--allow-*`)** — Zero filesystem, network, environment, or subprocess access unless explicitly granted via fine-grained Deno-style flags.
- **Batteries-Included `ob:*` Stdlib** — HTTP server & client, **bundled SQLite**, JSON, FS, Path, Env, Process, SHA-256 Crypto, Embed, and HTML SSR — all implemented in Rust.
- **Decentralized Package Manager** — Install directly from GitHub (`owner/repo@version`) with HTTP tarball streaming, a global content-addressable cache using hardlinks, and deterministic SHA-256 verification via `ob.lock`.
- **Single-File Executables + Embedded Assets** — Compile your runtime, Lua code, and static files (`[embed]`) into one self-contained binary with `ob build --compile`.
- **Fullstack Web (`.luax` + JS Target)** — Write JSX-like declarative components inside Lua for server-side rendering or transpile directly to modern JavaScript (`--target js`).
- **Built-in Developer Experience** — Integrated test runner (`ob test`), interactive REPL (`ob repl`), inline evaluation (`ob eval`), and hot-reload watch mode (`--watch`).

---

## Installation

> **Prerequisite:** Rust / Cargo with **Edition 2024** support (Rust 1.85+). Works on macOS, Linux, and Windows.

### Install via Cargo (Git)

```bash
cargo install --git https://github.com/k-wrk/Orbita.git
ob --version
```

### Build from Source

```bash
git clone https://github.com/k-wrk/Orbita.git
cd Orbita
cargo install --path .
```

---

## Quickstart

```bash
mkdir my-app && cd my-app
ob init my-app
ob run src/main.tyl
```

`ob init` scaffolds `ob.toml`, `src/main.tyl`, and adds `.ob/` to `.gitignore`.

---

## Code Examples

### HTTP Server with `.luax` SSR

Write HTML-like components directly inside Lua and serve them with `ob:http`:

```lua
-- src/server.luax
local http = require("ob:http")

local function Page(props: { title: string })
    return (
        <html>
            <body>
                <h1>{props.title}</h1>
                <p>Rendered directly in Orbita's Luau VM.</p>
            </body>
        </html>
    )
end

http.serve({ port = 3000 }, function(req)
    return <Page title="Orbita Fullstack" />
end)
```

```bash
ob run --allow-net=127.0.0.1:3000 src/server.luax
```

### Bundled SQLite & JSON

SQLite is compiled directly into the `ob` binary — zero system libraries required:

```lua
-- src/db.tyl
local sqlite = require("ob:sqlite")
local json = require("ob:json")

local db = sqlite.open(":memory:")
db:exec("CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT)")
db:exec("INSERT INTO users (name) VALUES (?)", { "Ada Lovelace" })

local rows = db:query("SELECT id, name FROM users")
print(json.encode_pretty(rows))
db:close()
```

```bash
ob run src/db.tyl
```

### Built-in Test Runner

```lua
-- src/math_test.tyl
describe("Typed Math", function()
    test("adds two numbers", function()
        local function add(a: number, b: number): number
            return a + b
        end
        expect(add(2, 3)).to_be(5)
    end)
end)
```

```bash
ob test
```

### Single-File Binary + Embedded Assets

```lua
-- src/app.tyl
local embed = require("ob:embed")
local html: string = embed.read("assets/index.html")
print(html)
```

```bash
# Bundle runtime + code + assets/** into a single standalone executable
ob build src/app.tyl --compile --embed "assets/**" -o dist/my-app
./dist/my-app
```

### Compile Lua / `.luax` to JavaScript

```lua
-- src/card.luax
function Card(props: { title: string })
    local msg: string = "Card: " .. props.title
    return <section class="card"><h2>{msg}</h2></section>
end
```

```bash
ob build src/card.luax --target js -o dist/card.js
```

---

## CLI Reference

| Command | Description |
| :--- | :--- |
| `ob init [name] [--web]` | Initialize a new project (`--web` scaffolds a fullstack web app). |
| `ob g <app\|route\|component\|migration> <target>` | Generate modular apps, paired `.tyl`/`.html` routes, components, or SQL migrations. |
| `ob db <migrate\|status>` | Apply pending SQL migrations in `migrations/` or inspect status. |
| `ob run <file\|script> [--watch] [perms]` | Run a `.lua`, `.tyl`, or `.luax` file in the Luau runtime (with browser Live Reload in `--watch`). |
| `ob eval <code> [perms]` | Evaluate a Lua / TypeLua snippet directly. |
| `ob repl [perms]` | Start the interactive Luau / TypeLua REPL. |
| `ob test [path] [perms]` | Discover and run `*_test.{lua,tyl}` and `*.test.{lua,tyl}` suites. |
| `ob build <entry> --compile [-o out]` | Compile runtime, code, and embedded assets into a single executable. |
| `ob build <entry> --target js [-o out]` | Compile `.lua`, `.tyl`, or `.luax` to modern JavaScript. |
| `ob add [alias=]owner/repo@ref` | Add a GitHub dependency to `ob.toml` and sync immediately. |
| `ob remove <alias>` | Remove a dependency from `ob.toml`, `ob.lock`, and `.ob/packages/`. |
| `ob sync` | Sync dependencies from `ob.toml` / `ob.lock` using the global hardlink cache. |
| `ob tree` | Display the dependency tree, sync status, and SHA-256 hashes. |
| `ob cache clean [--dry-run]` | Clean the global content-addressable package cache. |

---

## Built-in Standard Library (`ob:*`)

Import native Rust modules with `require("ob:<module>")`:

| Module | Description | Permission |
| :--- | :--- | :--- |
| [`ob:http`](https://k-wrk.github.io/Orbita/stdlib/http/) | Hyper HTTP/1.1 & HTTP/2 server (Keep-Alive, Gzip, graceful shutdown) and client (`fetch`) | `--allow-net` |
| [`ob:router`](https://k-wrk.github.io/Orbita/fullstack/meta-framework/) | File-based router, apps, `.tyl`/`.html`/`.css` pairing, validation, cookies, flash, multipart, CSRF, CORS, rate limit | None |
| [`ob:db`](https://k-wrk.github.io/Orbita/stdlib/db/) | Declarative Table schema, fluent SQL DSL (`:join`, `:where`), ActiveRecord/Django shortcuts, transactions | `--allow-read` + `--allow-write` (disk) |
| [`ob:config`](https://k-wrk.github.io/Orbita/stdlib/db/) | 12-Factor runtime config (`ENV` > `config.toml` > defaults) | None |
| [`ob:fs`](https://k-wrk.github.io/Orbita/stdlib/fs-and-env/) | Read, write, list, and inspect files & directories | `--allow-read` / `--allow-write` |
| [`ob:path`](https://k-wrk.github.io/Orbita/stdlib/fs-and-env/) | Cross-platform path helpers (`join`, `dirname`, `basename`, `ext`) | None |
| [`ob:env`](https://k-wrk.github.io/Orbita/stdlib/fs-and-env/) | Environment variables and `cwd` | `--allow-env` / `--allow-read` |
| [`ob:process`](https://k-wrk.github.io/Orbita/stdlib/fs-and-env/) | CLI args, subprocess `exec`, and `exit` | `--allow-run` (`exec`) |
| [`ob:sqlite`](https://k-wrk.github.io/Orbita/stdlib/data/) | Bundled SQLite database | `--allow-read` + `--allow-write` (disk) |
| [`ob:json`](https://k-wrk.github.io/Orbita/stdlib/data/) | Fast JSON encoding & decoding (`serde_json`) | None |
| [`ob:crypto`](https://k-wrk.github.io/Orbita/stdlib/data/) | SHA-256 hashing and hex encoding | None |
| [`ob:embed`](https://k-wrk.github.io/Orbita/stdlib/embed-and-html/) | Read embedded assets from compiled binaries | None |
| [`ob:html`](https://k-wrk.github.io/Orbita/stdlib/embed-and-html/) | `.luax` SSR engine (`jsx`, `render`, `escape`) | None |

---

## Security Permissions

Scripts run sandboxed by default. Grant only what your app needs:

```bash
ob run --allow-net=api.github.com --allow-read=./data src/app.tyl
```

Available flags: `--allow-read[=PATHS]`, `--allow-write[=PATHS]`, `--allow-net[=HOSTS]`, `--allow-env[=VARS]`, `--allow-run[=CMDS]`, or `-A` / `--allow-all`.

---

## Decentralized Package Manager

No central registry required. Declare dependencies directly from GitHub in `ob.toml`:

```toml
[package]
name = "my-app"
version = "0.1.0"
entry = "src/main.tyl"

[dependencies]
utils = "owner/lua-utils@v1.2.0"

[scripts]
dev = "ob run src/main.tyl --watch"

[embed]
include = ["assets/**"]
```

- Downloads tarballs via HTTP streaming (no `git clone` required; supports `GITHUB_TOKEN` for private repos).
- Verifies deterministic **SHA-256** hashes frozen in `ob.lock`.
- Stores packages once in `~/.cache/ob/` (override with `OB_CACHE_DIR`) and links them into `.ob/packages/` via hardlinks.

---

## Documentation

Full guides, API references, and examples are available at:

👉 **[https://k-wrk.github.io/Orbita/](https://k-wrk.github.io/Orbita/)**

---

## Contributing & Development

Contributions, issues, and feature requests are welcome!

```bash
# Run the test suite
cargo test

# Preview the documentation site locally (requires zensical)
zensical serve
```

---

## License

Licensed under the **Apache License, Version 2.0**. See [LICENSE](LICENSE) for details.
