# Orbita Blog & Releases

Release notes, architecture deep-dives, and announcements for **Orbita (`ob`)**.

---

## Posts & Releases

- **[Orbita v1.1.1: Project-aware ob --version and clean dev TUI exit](v1.1.1.md)** *(2026-12-26)*
  Delegates ob --version to the project's pinned version and removes extra blank lines when exiting ob run dev.
- **[Orbita v1.1.0: Router leak fix, custom mail headers, and polished dev TUI](v1.1.0.md)** *(2026-12-26)*
  Eliminates Lua reference leak in router middlewares, adds custom headers to mail.send, and upgrades the ob dev TUI.
- **[Orbita v1.0.0: Production-ready 1.0 release](v1.0.0.md)** *(2026-12-21)*
  First stable release with semantic versioning guarantee, full security hardening, and production-ready TypeLua runtime.
- **[Orbita v0.9.27: Unified `ob run`, async `ob:mongo`, security hardening, and new docs](v0.9.27.md)** *(2026-12-20)*
  Unified `ob run` for scripts and custom commands, async `ob:mongo` VM yield, CLI/runtime security hardening pass, and reorganized documentation with modern typography.
- **[Orbita v0.9.26: Steadier Redis, faster releases](v0.9.26.md)** *(2026-12-19)*
  The Redis rate limit keeps its connections and no longer hangs on a silent Redis; the release workflow warms its build cache.
- **[Orbita v0.9.25: The terminal](v0.9.25.md)** *(2026-12-19)*
  Colors and formatting on every command, `--color`, examples at the end of `--help`, and a spinner while it downloads.
- **[Orbita v0.9.24: Hardening TLS](v0.9.24.md)** *(2026-12-19)*
  TLS no longer falls back to plain HTTP when half-configured, `ob doctor` checks expiry and key, and the Redis rate limit gets its integration test.
- **[Orbita v0.9.23: Closing the gaps](v0.9.23.md)** *(2026-12-19)*
  Islands get `ref`, `onMount` and `onCleanup` and redraw by patching; resources get nested membership and `on_delete`; a language per request; and a dozen fixes found while building a real app on Orbita.
- **[Orbita v0.9.22: Realtime across workers](v0.9.22.md)** *(2026-12-19)*
  `ob:broadcast` and presence reach every worker: the parent process relays what the workers publish. A message arrived at 26% to 29% of the subscribers with four workers before; now at all of them.
- **[Orbita v0.9.21: Agents on a leash](v0.9.21.md)** *(2026-12-19)*
  Agent mode with narrower permissions and an audit log, `ob agent log`, and a clear "generate first, edit second" rule for agents.
- **[Orbita v0.9.20: Faster under load](v0.9.20.md)** *(2026-12-18)*
  PostgreSQL waits release the worker, `db:batch`, supervised workers, a lighter request path, and `ob:broadcast` that delivers over WebSockets.
- **[Orbita v0.9.19: Everyday work](v0.9.19.md)** *(2026-12-16)*
  Pages that update, typed validation, safer database commands, uploads, dates, icons, a terminal panel for `ob run dev`, JSON output for the checks, and `AGENTS.md` in every new project.
- **[Orbita v0.9.17: Surface audit and removals](v0.9.17.md)** *(2026-12-16)*
  The deprecated names are gone, ACME serving is removed, the `problem+json` shape and each module's stability are frozen, and `UPGRADE.md` now follows the surface.
- **[Orbita v0.9.16: Distribution packaging and `orbita-cli`](v0.9.16.md)** *(2026-12-13)*
  `orbita-cli` crates.io packaging, `cargo-binstall` overrides for Linux musl and Windows ARM64, and Homebrew/Scoop/Winget manifest generation.
- **[Orbita v0.9.14: Production ops, native TLS, and Cargo backend features](v0.9.14.md)** *(2026-12-13)*
  Shared Redis rate limiting, native HTTPS/TLS + ACME HTTP-01, Windows ARM64 & Linux musl binaries, and optional Cargo features per backend.
- **[Orbita v0.9.13: Windows PowerShell installer and toolchain lifecycle](v0.9.13.md)** *(2026-12-13)*
  `install.ps1` for Windows, `ob.lock` Orbita version locking, `ob upgrade`, and `ob self prune`.
- **[Orbita v0.9.12: `ob:admin` graduated from experimental](v0.9.12.md)** *(2026-12-13)*
  Store-agnostic `admin.sources`, automatic resource config, offline themes, FK dropdowns, and `/admin/queue`.
- **[Orbita v0.9.11: Resource memberships, expiry pruning, and `src/app.tyl`](v0.9.11.md)** *(2026-12-13)*
  Resource `[membership]` per-parent roles, `expires_in` + `ob db prune`, `:where_in` in `ob:db`, and `src/app.tyl` web scaffold.
- **[Orbita v0.9.10: Async pages, streaming SSE, and testing ergonomics](v0.9.10.md)** *(2026-12-13)*
  Async page routes and layouts, live streaming `ctx:sse`, `ob test` auto-migrations, `--watch`, `--coverage`/`--lcov`, and derived network permissions.
- **[Orbita v0.9.9: Security & reliability hardening](v0.9.9.md)** *(2026-12-13)*
  Security and stability fixes across HTTP/2, WebSockets/broadcast, MongoDB, queues, resources, mail, permissions, TLS for Redis & MySQL, toolchain, and installers.
- **[Orbita v0.9.8: One version per project](v0.9.8.md)** *(2026-12-13)*
  `[project] orbita` pins the version, `ob` runs the project on it, `ob install` fetches it with a checksum; plus the fixes found building a whole app.
- **[Orbita v0.9.7: Resources](v0.9.7.md)** *(2026-12-12)*
  One file per resource: model, CRUD routes, validation, migration and test for SQL or MongoDB, and a diff that follows your edits.
- **[Orbita v0.9.6: Queues](v0.9.6.md)** *(2026-12-12)*
  A real job queue: workers, retries, unique jobs, chains, schedules, and drivers for your database, Redis, SQS and RabbitMQ.
- **[Orbita v0.9.5: Trust](v0.9.5.md)** *(2026-12-12)*
  An access log with request ids, guides verified by running them, tests on macOS and Windows, and the 1.0 promise.
- **[Orbita v0.9.4: Column types](v0.9.4.md)** *(2026-12-12)*
  Dates, decimals, JSON and UUIDs read and write as text on PostgreSQL and MySQL.
- **[Orbita v0.9.3: Distribution & tooling](v0.9.3.md)** *(2026-12-12)*
  `ob test --filter`, Linux ARM64 binaries with checksums, and the MSRV checked in CI.
- **[Orbita v0.9.2: Operability](v0.9.2.md)** *(2026-12-12)*
  Request ids, one instance migrates at a time, SIGTERM drains requests, and fixes found on real PostgreSQL and MySQL.
- **[Orbita v0.9.1: English & safe defaults](v0.9.1.md)** *(2026-12-12)*
  English validation messages with `ob g locale`, the signing secret checked at boot, `ob test` off the development database, and the public surface recorded in a test. Three breaking changes, each with a one-line migration.
- **[Orbita v0.9.0: Stabilisation](v0.9.0.md)** *(2026-12-12)*
  A `jwt_sign` expiry bug fixed, task guides from `ob init` to production, documentation checked in tests, one list of deprecations, and the experimental `ob:admin`. No breaking changes.
- **[Orbita v0.8.0: Operating It](v0.8.0.md)** *(2026-12-12)*
  Health endpoints, `ob config show` with config validation, `ob test --database --reset`, `ob db prepare`, RFC 7807 `problem+json` errors with `ctx:problem`, and a PostgreSQL fix. Two breaking changes.
- **[Orbita v0.7.0: the Developer Kit](v0.7.0.md)** *(2026-12-12)*
  `ob g model` (model + migration + test), `ob db migrate --generate` (migrations from your models), a project kit in every scaffold (`justfile`, `docker-compose.yml`, `infra/dev.sh`, ADRs), four agent skills, and every guide bundled into `ob docs` / `ob search`.
- **[Orbita v0.6.0 — Foundations: `ob doctor`, `ob routes`, Security Hardening & Fuzzing](v0.6.0.md)** *(2026-12-12)*
  `ob doctor`, `ob routes`, a full security audit closed (`cargo audit` 26 → 0), PostgreSQL TLS, `ob:mongo` hardening, the new `ob fmt`, end-to-end CLI tests, eight fuzz targets and CI gates.
- **[Orbita v0.5.0 — Postgres/MySQL, Auth, `ob:cli`, Path Aliases & Rebrand](v0.5.0.md)** *(2026-12-08)*
  PostgreSQL & MySQL in `ob:db`, `ob db rollback`/`seed`, SQLite & Redis cache drivers, `ob:auth` (JWT, signed cookies, Policies), `ob:i18n`, `ob:cli` + `ob cmd` + `--api`/`--cli`, `@src/` path aliases, `ob console`, `ob tailwind`, AI Agents (`--agent-init`, `ob docs`, `llms.txt`), TypeLua Guide, and new Blue & Gold rebrand.
- **[Orbita v0.4.0 — Durable Workflows, Batteries & AI-First DX](v0.4.0.md)** *(2026-12-01)*
  Native Durable Workflows (`ob:workflow` on SQLite WAL + `ob:queue`, zero external orchestrators), unified `ob:storage` (local + S3/R2/MinIO), `ob:mail` (SMTP/Mailtrap + Resend + `.html` templates), `ob:broadcast` realtime channels, `ob:context`, `ob:feature`, signed URLs, in-process `app:test_request(...)` + `fake()`, and AI-First `ob init` (`AGENTS.md` + skills).
- **[Orbita v0.3.0 — Multi-Core Workers, Real-Time (WS/SSE), Queues, Observability & Editor Tooling](v0.3.0.md)** *(2026-12-01)*
  `SO_REUSEPORT` multi-core workers, native WebSockets & SSE, persistent `ob:queue` + `ob:cron`, `ob:log` + Prometheus `/metrics`, Radix Tree router, `ob:db` WAL pool, `ob fmt`/`ob lint`/`ob lsp`, VS Code extension, Criterion benches, and precompiled binaries.
- **[Orbita v0.2.2 — Luau JIT, Zero-Alloc Router & 2x–3.6x Faster Runtime](v0.2.2.md)** *(2026-11-30)*
  Native Luau JIT, shared `ctx` metatable with lazy body parsing, O(1) static route lookup, SQLite `prepare_cached` + WAL reader pool, compiled `.html` bytecode caching, direct JSON streaming, and \$12 Droplet benchmarks (19.3k RPS baseline, 5.7k RPS SSR).
- **[Orbita v0.2.1 — Three-Layer Caching, Reactive Islands & Nginx Deploy](v0.2.1.md)** *(2026-11-30)*
  Native 3-layer caching (`ob:cache`, compiled `.html` templates, `ETag`/`304`/`{{ asset(...) }}`), reactive Islands with `reactive()`/`signal()` and shared stores via `require()`, plus the Nginx deploy guide and 5-part Mini Blog tutorial.
- **[Three-Layer Caching & Revamped Fullstack Docs](three-layer-caching.md)** *(2026-11-30)*
  Native 3-layer caching (compiled `.html` templates, HTTP `ETag`/`304`/`{{ asset(...) }}`, and `ob:cache` with TTL & LRU) plus a revamped Fullstack Web section with a 5-part Mini Blog tutorial.
- **[Orbita v0.2.0 — The Fullstack Meta-Framework Release](v0.2.0.md)** *(2026-11-29)*
  Introducing `ob:router`, `.tyl` + `.html` + `.css` templates with `@if`/`@for`, `ob:db` (fluent schema DSL + ORM + JOINs + migrations), Hyper HTTP/1.1 & HTTP/2 with Gzip & Graceful Shutdown, Argon2id, CLI generators (`ob g`), and automatic browser Live Reload.
- **[Orbita v0.1.0 — Initial Release](v0.1.0.md)** *(2026-11-29)*
  Embedded Luau VM, TypeLua (`.tyl`), explicit capability permissions, decentralized GitHub package manager, single-file executables, `.luax` SSR, and JS compilation target.
