# Standard Library Overview (`ob:*`)

All built-in Orbita modules are implemented in **Rust**, compiled directly into the `ob` binary, and imported via `require("ob:<module>")`.

## Module Catalog

| Module | Purpose | Required Permission |
| :--- | :--- | :--- |
| [`ob:http`](http.md) | HTTP/1.1 & HTTP/2 server (`serve`), WebSockets (`ws`), multi-core workers & HTTP client (`fetch`) | `--allow-net` |
| [`ob:router`](../fullstack/meta-framework.md) | Fullstack file-based & fluent router, Radix Tree, middlewares, CSRF, SSE, `/metrics`, validation | None |
| [`ob:db`](db.md) | Declarative SQLite ORM/DSL (`table`, `find`, `where`, `join`, `transaction`) with WAL reader pool | `--allow-read` + `--allow-write` (disk files only) |
| [`ob:cache`](cache.md) | Thread-safe in-memory KV cache (`RwLock` + `Arc`) with TTL, LRU eviction, `remember`, and HTTP/template caching | None |
| [`ob:log`](observability.md) | Structured JSON logger (`debug`/`info`/`warn`/`error`) & Prometheus `/metrics` exposition | None |
| [`ob:queue`](jobs.md) | Persistent SQLite WAL background job queue (`push`, `process_once`, `stats`) with exponential backoff | `--allow-read` + `--allow-write` (disk files only) |
| [`ob:cron`](jobs.md) | Async interval scheduler (`every`) & non-blocking `sleep` | None |
| [`ob:config`](config.md) | 12-Factor runtime configuration (`config.toml` + `HOST`/`PORT`/`ORBITA_DB` env overrides) | None |
| [`ob:fs`](fs-and-env.md) | Read, write, list, and inspect files and directories | `--allow-read` / `--allow-write` |
| [`ob:path`](fs-and-env.md) | Path helpers (`join`, `dirname`, `basename`, `ext`) | None |
| [`ob:env`](fs-and-env.md) | Environment variables and current working directory (`cwd`) | `--allow-env` / `--allow-read` |
| [`ob:process`](fs-and-env.md) | CLI arguments, subprocess `exec`, and `exit` | `--allow-run` (`exec` only) |
| [`ob:sqlite`](data.md) | Bundled SQLite database (zero system dependencies) | `--allow-read` + `--allow-write` (disk files only) |
| [`ob:json`](data.md) | Fast JSON encoding/decoding via `serde_json` | None |
| [`ob:crypto`](data.md) | `sha256`, `hex_encode`, `random_hex`, and Argon2id password hashing (`hash_password` / `verify_password`) | None |
| [`ob:embed`](embed-and-html.md) | Read files embedded in compiled binaries (Go-style) | None |
| [`ob:html`](embed-and-html.md) | SSR engine for `.html` templates and `.luax` (`template`, `render_template`, `raw`, `island`, `asset`, `jsx`, `render`, `escape`) | None |

## Built-in Globals

Every script also has access to the global `ob` table:

- `ob.version` — current Orbita runtime version string.
- `ob.args` — 1-indexed array of extra CLI arguments passed to the script.
- `ob.class(base?)` — native OOP helper supporting `.new(...)`, callable constructors, `init`, and single inheritance without manual metatable boilerplate.
- `ob.jsx` / `ob_jsx` — virtual node helper used by the `.luax` transpiler.
