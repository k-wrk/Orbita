<div align="center">
  <img src="docs/assets/logo.svg" alt="Orbita logo" width="96" height="96" />
  <h1>Orbita</h1>
  <p>
    <strong>The fast, batteries-included platform for TypeLua (<code>.tyl</code>).</strong>
  </p>
  <p>
    <em>Modern Lua with Optional Static Typing • Fullstack Web (<code>--web</code>) • REST APIs (<code>--api</code>) • Terminal CLIs (<code>--cli</code>) • Single-File Binaries</em>
  </p>

  <p>
    <a href="https://k-wrk.github.io/Orbita/"><img src="https://img.shields.io/badge/docs-k--wrk.github.io%2FOrbita-1d4ed8?style=flat-square" alt="Documentation" /></a>
    <a href="https://github.com/k-wrk/Orbita/releases/tag/v0.9.25"><img src="https://img.shields.io/badge/version-v0.9.25-f59e0b?style=flat-square" alt="Version v0.9.25" /></a>
    <a href="https://github.com/k-wrk/Orbita/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/k-wrk/Orbita/ci.yml?label=ci&style=flat-square" alt="CI Workflow" /></a>
    <a href="https://github.com/k-wrk/Orbita/actions/workflows/docs.yml"><img src="https://img.shields.io/github/actions/workflow/status/k-wrk/Orbita/docs.yml?label=docs&style=flat-square" alt="Docs Workflow" /></a>
    <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-22c55e?style=flat-square" alt="Apache-2.0 License" /></a>
  </p>

  <p>
    <a href="https://k-wrk.github.io/Orbita/">Documentation</a> •
    <a href="https://k-wrk.github.io/Orbita/guides/first-api/">Your First API</a> •
    <a href="https://k-wrk.github.io/Orbita/typelua/">Learn TypeLua</a> •
    <a href="https://k-wrk.github.io/Orbita/fullstack/">Fullstack Guide</a> •
    <a href="https://k-wrk.github.io/Orbita/stdlib/overview/"><code>ob:*</code> Stdlib</a> •
    <a href="https://k-wrk.github.io/Orbita/llms.txt"><code>llms.txt</code></a> •
    <a href="https://k-wrk.github.io/orbita-bench/">Benchmarks</a>
  </p>
</div>

---

## What is Orbita?

**TypeLua (`.tyl`)** is modern Lua with optional static typing — 100% Lua-compatible with zero build step. **Orbita (`ob`)** pairs TypeLua with a native Rust/Tokio runtime and a complete fullstack platform inspired by **Elixir**, **Laravel**, **Django**, **Deno**, and **Go**:

- **Three Project Scaffolds** — `ob init --web` (Fullstack SSR + Islands), `ob init --api` (JSON REST API with CORS, Rate Limit & JWT), and `ob init --cli` (standalone terminal tools).
- **Clean `.tyl` + `.html` Views & Reactive Islands** — Angular/Vue-style `.html` templates (`@if`, `@for ... @empty`, `:attr`, `<slot />`, `{{ asset() }}`) plus client-side Islands using `reactive()` / `signal()` auto-compiled to ES Modules (zero Node.js).
- **Multi-Database `ob:db` + Migrations** — Unified API for **SQLite** (bundled WAL pool), **PostgreSQL** (pooled), and **MySQL**, with ActiveRecord shortcuts, `JOIN` DSL, `ob db migrate`, `ob db rollback`, and `ob db seed`.
- **MongoDB (`ob:mongo`)** — Document store with an ActiveRecord-style ORM: collections as models, BSON filters, aggregation pipelines, and index management, backed by a multi-threaded driver pool.
- **Three-Layer Caching (`ob:cache`)** — Automatic compiled template cache, HTTP `ETag` / `304` / `{{ asset(...) }}`, and pluggable **Memory**, **SQLite (Solid Cache)**, and **Redis/Valkey** drivers.
- **Auth, Security & Batteries Included** — `ob:auth` (HS256 JWT, signed cookies, Policies/Gates, `ob g auth`), Argon2id passwords, CSRF/CORS/Rate Limit, Durable Workflows, Queues/Cron, Storage (Local + S3/R2), Mail, WebSockets/SSE, Broadcast, and `ob:i18n`.
- **Terminal CLIs & Custom Commands** — `ob:cli` subcommand parser + Charm/SymfonyStyle UI (`box`, `table`, `progress`, `ask`, `confirm`, `choose`) and Laravel Artisan-style `ob cmd <name>`.
- **Path Aliases & Zero-Friction DX** — Built-in `@src/` alias + custom `[paths]` in `ob.toml`, `ob console` (`tinker`), `/__orbita/debug` Dev Profiler, `ob tailwind`, `ob fmt`, `ob lint`, `ob lsp`, and **AI Agent tooling** (`ob init --agent-init`, `ob docs`, `ob search`, `llms.txt`).
- **Single-File Executables** — Bundle runtime, TypeLua code, `.html` templates, and `public/` assets into one standalone binary with `ob build --compile`.

---

## Installation

### macOS & Linux (1-line installer)

```bash
curl -fsSL https://k-wrk.github.io/Orbita/install.sh | sh
ob --version
```

### Windows

In PowerShell: `irm https://k-wrk.github.io/Orbita/install.ps1 | iex`. Or download `ob-windows-x64.zip` or `ob-windows-arm64.zip` from the [latest release](https://github.com/k-wrk/Orbita/releases/latest),
put `ob.exe` in a folder on your `PATH`, or use Cargo below, or WSL with the installer above. Details:
[Installation](https://k-wrk.github.io/Orbita/getting-started/installation/).

### Via Cargo (macOS, Linux & Windows — Rust 1.94.1+)

```bash
cargo install --git https://github.com/k-wrk/Orbita.git orbita-cli
ob --version
```

---

## Quickstart

```bash
# 1. Fullstack Web App (SSR .html + Reactive Islands + Auth)
ob init my-app --web && cd my-app
ob g auth
ob run dev

# 2. JSON REST API (CORS + Rate Limit + JWT + ob:db)
ob init my-api --api && cd my-api
ob run dev

# 3. Standalone Terminal CLI (ob:cli + single binary)
ob init my-tool --cli && cd my-tool
ob run --allow-read=. src/main.tyl -- greet --name Orbita
ob run build && ./dist/my-tool greet --shout
```

---

## Example code

### Fullstack Route with `ob:cache`, `ob:db` & `@src/` Alias

```lua
-- src/apps/posts/routes/posts/[id].tyl
local cache = require("ob:cache")
local Posts = require("@src/apps/posts/model")

return {
    load = function(ctx)
        local id: string = ctx.params.id
        local post = cache.remember("post:" .. id, 300, function()
            return Posts:find(id)
        end)
        if not post then
            return ctx:not_found()
        end
        return { post = post }
    end,
}
```

### Terminal CLI with `ob:cli`

```lua
local cli = require("ob:cli")
local app = cli.new("ops", "1.0.0", "Deployment CLI")

app:command("status", "Check environment health", {
    { name = "env", flag = "--env", type = "string", default = "production" },
}, function(args, io)
    io.title("System Status")
    io.table({ "Service", "Env", "State" }, {
        { "API", args.env, "HEALTHY" },
        { "DB", args.env, "CONNECTED" },
    })
    io.success("Ready to ship!")
end)

app:run()
```

### Background jobs with `ob:queue` and `ob worker`

```lua
-- src/jobs.tyl: required by the web server and by the worker
local queue = require("ob:queue")

queue.define("send_welcome", { tries = 5, backoff = { "10s", "1m", "10m" }, timeout = "30s" },
    function(payload, job)
        send_mail(payload.email)
    end)
```

```lua
-- in a route: the job exists only if the transaction commits
conn:transaction(function()
    local user = Users:create({ email = email })
    queue.dispatch("send_welcome", { email = email }, { unique_key = "welcome:" .. user.id })
end)
```

```bash
ob worker --queue default --concurrency 8   # retries, timeouts and graceful SIGTERM included
```

---

## CLI Cheat Sheet

| Command | Description |
| :--- | :--- |
| `ob init [name] [--web \| --api \| --cli \| --agent \| --no-agent]` | Scaffold a project or generate `AGENTS.md` |
| `ob g app\|route\|component\|migration\|model\|resource\|auth\|command` | Rails/Laravel-style code generators (`ob g model Post title:string` writes model, migration and test) |
| `ob g resource`, `ob resource diff\|apply` | A resource file (`resources/post.toml`) becomes a model, CRUD routes, validation, a migration and a test; edit it and `diff`/`apply` keep the code in step |
| `ob run [--watch] <file\|script>` | Run TypeLua/Lua with optional Live Reload |
| `ob db migrate [--generate\|--dry-run\|--yes] \| rollback \| seed \| status \| prepare \| backup \| prune` | SQL migrations, seeds & expiry pruning (SQLite, Postgres, MySQL); `--generate` writes a migration from your models |
| `ob docs ob:mongo` | MongoDB document store & ORM reference |
| `ob cmd [name] [args...]` | Run custom project commands from `src/commands/` |
| `ob console` (`ob tinker`) | Project-aware interactive REPL |
| `ob test [path] [--watch] [--coverage] [--database URL [--reset]]` | Run `*_test.tyl` / `*_test.lua` suites with auto-migrations, watch mode, line coverage, or against PostgreSQL/MySQL |
| `ob build <entry> --compile [-o dist/app]` | Compile into a single standalone executable |
| `ob docs [topic]` / `ob search <query>` | Built-in offline documentation reference |
| `ob tailwind [args...]` | Zero-Node standalone Tailwind CSS v4 CLI |
| `ob fmt` / `ob lint` / `ob lsp` | Formatter, linter, and Language Server |
| `ob config show [--json]` | Prints the resolved configuration with secrets masked |
| `ob worker [file] [--queue q1,q2] [--concurrency N]` / `ob queue stats\|failed\|retry\|flush\|pause\|check-driver` | Run the job worker; inspect and operate the queue |
| `ob tasks [--json]` | Lists the `[scripts]` of `ob.toml`, the ones `ob run <name>` runs |
| `ob doctor [--json] [--strict]` | Checks config, production secrets, database, migrations and lockfile drift |
| `ob routes [file] [--json]` | Prints the routing table without serving |
| `ob install [V]` / `ob upgrade` / `ob self list\|lock\|prune` | Manage pinned Orbita versions per project (`ob.toml` + `ob.lock`) |

---

## Roadmap

Orbita is heading to **v1.0.0**. Every release is summarised in
[`CHANGELOG.md`](CHANGELOG.md):

| Milestone | Theme |
| :--- | :--- |
| **0.6.0** | Foundations — CI gates, `ob doctor`, `ob routes`, security hardening, fuzzing, CLI tests |
| **0.7.0** | Developer kit — full guides bundled in the binary, project scaffolding with `just`/`infra`, `ob g model`, schema-derived migrations |
| **0.8.0** | Operations — health endpoints, Problem+JSON, `ob test --database`, `ob config show`, `ob db prepare` |
| **0.9.0** | Stabilisation — task-oriented guides, polish, feature freeze |
| **0.9.1** | English & safe defaults — English messages, `ob g locale`, secret checked at boot, tests off the dev database, surface snapshot |
| **0.9.2** | Operability — request ids, migration lock, SIGTERM drain, the operating contract, PostgreSQL/MySQL fixes |
| **0.9.3** | Distribution & tooling — `ob test --filter`, Linux ARM64 and checksums, MSRV in CI |
| **0.9.4** | Column types — dates, decimals, JSON and UUIDs read and write on PostgreSQL and MySQL |
| **0.9.5** | Trust — access log, guides checked by running them, tests on macOS and Windows, the 1.0 promise |
| **0.9.7** | Resources — `resources/<name>.toml` generates model, CRUD routes, validation, migration and test for SQL or MongoDB; `ob resource diff` and `apply` follow your edits |
| **0.9.6** | Queues — `ob worker`, retries and backoff, unique jobs, chains, batches, middleware, schedules; database, Redis, SQS and RabbitMQ drivers, or your own in Lua |
| **0.9.8** | One version per project — `[project] orbita` in `ob.toml`, `ob` hands the command to the installed version that satisfies it, `ob install` and `ob self list`; the fixes of the first real app built end to end (resources with relations, async middlewares, `[cache]` applied) |
| **0.9.9** | Security & reliability hardening — Mongo `update_one`/`delete_one` and filter recursion, non-blocking broadcast WebSockets, HTTP/2 cookie preservation, `check_net` authority parsing & queue enforcement, Redis/MySQL TLS via `rustls`, resource/admin hardening, Tailwind & installer fixes |
| **0.9.10** | Async & testing — async page routes/layouts, real streaming SSE (`ctx:sse`), `ob test` auto-migrations, `--watch`, `--coverage`/`--lcov`, and derived network permissions |
| **0.9.11** | Resources & queries — `[membership]` per-parent roles, `expires_in` + `ob db prune`, `ob:db` `:where_in()`, and `src/app.tyl` web scaffold |
| **0.9.12** | Admin UI graduated — store-agnostic `admin.sources` (SQL, Mongo, memory), resource auto-config, offline themes, FK dropdowns, and `/admin/queue` |
| **0.9.13** | Toolchain & Windows — `install.ps1` PowerShell installer, `ob upgrade`, `ob self prune`, and `ob.lock` Orbita version locking |
| **0.9.14** | Production operations — shared Redis rate limiting, native TLS + ACME HTTP-01, Windows ARM64 & Linux musl binaries, and optional Cargo features per backend |
| **0.9.16** | Distribution — the `orbita-cli` package name (Orbita is not published on crates.io), musl/Win-ARM64 targets, and Homebrew/Scoop/Winget manifest generator |
| **0.9.17** | Surface audit — deprecated names and ACME serving removed, `ob_sha256$` hashes no longer verify, `problem+json` shape and module stability frozen, `UPGRADE.md` tied to the surface |
| **0.9.25** | The terminal — colors and formatting on every command, `--color`, examples in `--help` |
| **0.9.24** | Hardening — TLS fails closed, `ob doctor` checks the certificate, tests for TLS and the Redis rate limit |
| **0.9.23** | Closing the gaps — islands with `ref`/`onMount` that redraw by patching, nested membership, `on_delete`, a language per request |
| **0.9.22** | Realtime across workers — `ob:broadcast` and presence reach every worker, through a relay in the parent process |
| **0.9.21** | Agents on a leash — agent mode with narrower permissions, an audit log and `ob agent log`; "generate first, edit second" in the agent kit |
| **0.9.20** | Faster under load — PostgreSQL waits no longer hold a worker, `db:batch`, supervised workers, a faster request path, `ob:broadcast` delivers over WebSockets |
| **0.9.19** | Everyday work — pages that update (`data-live`), validation with typed values, safer `ob db` commands, uploads, `ob:time`, Heroicons, a terminal panel for `ob run dev`, `--json` on `ob test`/`ob lint`/`ob db status`, `AGENTS.md` by default |
| **1.0.0** | Stable — semantic versioning guarantee, distribution everywhere |

Until 1.0, a minor version may change public APIs; a patch release never does. Breaking
changes are always called out in the release notes and, with the steps to take, in
[`UPGRADE.md`](UPGRADE.md).

### The 1.0 compatibility promise

From 1.0.0, [semantic versioning](https://semver.org/) applies to everything listed in
[`tests/snapshots/surface.txt`](tests/snapshots/surface.txt), which a test compares with the real
binary on every change:

- the `ob:*` modules, their functions and the methods of their objects;
- the fields of `ctx`;
- the `config.toml` sections and keys that `ob config show` and `ob doctor` validate;
- the CLI commands and flags;
- the shape of the `problem+json` error documents.

A `1.x.0` release may add to these. It never removes or changes the meaning of one: that needs
`2.0.0`. A feature is deprecated for at least one minor release, with a warning, before it is
removed. Modules explicitly marked **experimental** are outside the promise.

---

## License

Apache-2.0 — see [LICENSE](LICENSE).
