# Standard Library Overview (`ob:*`)

## Introduction

Every module in Orbita's standard library is written in **native Rust**, statically compiled into the single `ob` executable, and imported with zero setup via `require("ob:<module>")`.

Instead of hunting through dozens of third-party packages for routing, SQL pools, Argon2id hashing, JWTs, caching, background jobs, or terminal UI, Orbita gives you one cohesive, batteries-included toolkit designed to work together cleanly across **Web apps (`--web`)**, **REST APIs (`--api`)**, and **CLI tools (`--cli`)**.

---

## Complete Module Catalog

## Stability

Every module is **stable** unless the table below says otherwise. From 1.0, a stable module's functions, methods and
options follow [semantic versioning](https://semver.org/): they can be added to in a minor release and are only removed
or changed in a major one. An **experimental** module may change in a minor release and is outside that promise.
Names that start with `_` are private to the runtime and are not part of it either.

| Module | Status | Note |
| :--- | :--- | :--- |
| `ob:feature` (inside `ob:context`) | experimental | Feature flags: the rule syntax may still change |
| `ob:workflow` | experimental | Durable workflows: the step and signal API may still change |
| `ob:admin` | stable | The admin UI mounted by `ob:admin`; its `resources/*.toml` keys are stable |
| every other `ob:*` module | stable | Including `ob:sqlite`, the low-level driver under `ob:db` |

### Web, HTTP & Realtime
| Module | Purpose | Required Permission |
| :--- | :--- | :--- |
| [`ob:http`](http.md) | HTTP/1.1 & HTTP/2 server (`serve`), WebSockets (`ws`), multi-core `SO_REUSEPORT` workers & pooled HTTP client (`fetch`) | `--allow-net` |
| [`ob:router`](../fullstack/meta-framework.md) | File-based & fluent Radix router, paired `.tyl`+`.html` views, middlewares, CSRF, CORS, rate limit, validation, SSE & `/metrics` | None |
| [`ob:html`](embed-and-html.md) | SSR template engine (`template`, `render_template`, `asset`, `island`, `raw`, `escape`, `jsx`, `render`) | None |
| [`ob:broadcast`](broadcast.md) | Pub/sub realtime channels for WebSockets & Server-Sent Events | None |

### Data, Caching & Storage
| Module | Purpose | Required Permission |
| :--- | :--- | :--- |
| [`ob:db`](db.md) | Multi-driver SQL DSL & Query Builder (**SQLite WAL**, **PostgreSQL**, **MySQL**) with pools, `JOIN`s, and `transaction()` | `--allow-read`/`write` or `--allow-net` |
| [`ob:mongo`](mongo.md) | **MongoDB** document store with an ActiveRecord-style ORM, BSON filters, aggregations, and indexes | `--allow-net` |
| [`ob:cache`](cache.md) | 3-Layer Cache with pluggable `memory`, `sqlite` (Solid Cache), and `redis` drivers (`remember`, `delete_prefix`) | `--allow-write` (sqlite) / `--allow-net` (redis) |
| [`ob:sqlite`](data.md) | Low-level bundled SQLite driver (WAL + reader pool, zero system libraries) | `--allow-read` + `--allow-write` |
| [`ob:storage`](storage.md) | Unified file storage for local disk and S3 / Cloudflare R2 (`put`, `get`, `delete`, `fake`) | `--allow-read`/`write` or `--allow-net` |
| [`ob:json`](data.md) | High-speed JSON serialization powered by Rust's `serde_json` | None |

### Security, Auth & Internationalization
| Module | Purpose | Required Permission |
| :--- | :--- | :--- |
| [`ob:auth`](auth.md) | HS256 JWTs, HMAC-SHA256 signed cookies, and declarative Gates & Policies (`define`, `can`, `authorize`) | None |
| [`ob:crypto`](data.md) | Argon2id password hashing (`hash_password` / `verify_password`), `sha256`, `hex_encode`, `random_hex` | None |
| [`ob:time`](time.md) | Format and relative dates from database text, locale names, fixed-offset time zones | none |
| [`ob:i18n`](i18n.md) | TOML/JSON locale catalogs, interpolation, and per-request locale switching | `--allow-read` |

### Background Jobs, Mail & Observability
| Module | Purpose | Required Permission |
| :--- | :--- | :--- |
| [`ob:queue`](jobs.md) | Durable SQLite-backed job queue with atomic leasing and exponential backoff retries | `--allow-read` + `--allow-write` |
| [`ob:cron`](jobs.md) | Async Tokio interval scheduler (`every`) & non-blocking `sleep` | None |
| [`ob:workflow`](workflows.md) | Durable, resumable step workflows with memoization and signals | `--allow-read` + `--allow-write` |
| [`ob:mail`](mail.md) | Transactional email over SMTP, Mailtrap, Resend, or `log` / `fake` drivers | `--allow-net` (SMTP/API) |
| [`ob:log`](observability.md) | Structured JSON / pretty logger (`debug`, `info`, `warn`, `error`) & Prometheus `/metrics` | None |
| [`ob:context`](context-and-features.md) | Request-scoped context propagation, feature flags (`ob:feature`), and HMAC signed URLs | None |

### System, Config & CLI
| Module | Purpose | Required Permission |
| :--- | :--- | :--- |
| [`ob:config`](config.md) | Spring Boot-style TOML profiles (`config.toml`, `config.<profile>.toml`, `config.local.toml`), `${VAR:default}`, `.env` fallback | None |
| [`ob:cli`](cli.md) | Subcommand & flag parser + Charm/SymfonyStyle terminal UI (`title`, `table`, `box`, `progress`, `ask`, `confirm`, `choose`) | None |
| [`ob:fs`](fs-and-env.md) | Sandboxed filesystem reads, writes, directory listings, and metadata (`stat`) | `--allow-read` / `--allow-write` |
| [`ob:path`](fs-and-env.md) | Cross-platform path helpers (`join`, `dirname`, `basename`, `ext`) | None |
| [`ob:env`](fs-and-env.md) | Environment variable lookup (OS env → `.env` fallback) & working directory (`cwd`) | `--allow-env` / `--allow-read` |
| [`ob:process`](fs-and-env.md) | CLI arguments (`args`), subprocess execution (`exec`), and process exit (`exit`) | `--allow-run` (`exec` only) |
| [`ob:embed`](embed-and-html.md) | Read files bundled inside single-file compiled binaries (`ob build --compile`) | None |

---

## Built-In Globals (`ob.*`)

Every TypeLua script also has access to the read-only global `ob` table without calling `require`:

- `ob.version` — Current Orbita runtime version string (e.g. `"0.9.16"`).
- `ob.args` — 1-indexed array of extra CLI arguments passed after `--`.
- `ob.class(base?)` — Ergonomic OOP class factory with `init` constructors and single inheritance.
- `ob.deprecate(what, instead, removed_in?)` — Print `deprecated: <what> will be removed in <removed_in>, use <instead>` to stderr, once per `what` (`removed_in` defaults to `"2.0"`). Use it in your own libraries; set `ORBITA_NO_DEPRECATIONS=1` to silence every deprecation warning.
- `ob.jsx` / `ob_jsx` — VNode helper used internally by `.luax` files.
