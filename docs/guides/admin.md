# Admin UI (`ob:admin`)

`ob:admin` generates a styled, offline-capable CRUD and operations interface over your `ob:db` tables,
`ob:mongo` collections, or custom Lua data sources. It reads per-model configuration from
`resources/<name>.toml` automatically, with `admin.mount` options as overrides.

## Quick Start

```lua
local router = require("ob:router")
local admin = require("ob:admin")
local Projects = require("./apps/projects/model")
local Tasks = require("./apps/tasks/model")

local app = router.new():use(router.csrf())

admin.mount(app, { Projects, Tasks }, {
    path  = "/admin",                                   -- default
    guard = function(ctx)                               -- required
        return ctx.user ~= nil and ctx.user.role == "admin"
    end,
})
```

| Route | What it does |
| :--- | :--- |
| `GET /admin` | Dashboard listing mounted models with row counts. |
| `GET /admin/assets/admin.css` | Embedded stylesheet (offline, cached with `ETag` and `304 Not Modified`). |
| `GET /admin/<table>` | Paginated list with search (`?q=`), filters (`?filter_<col>=`), and sorting (`?sort=`). |
| `GET /admin/<table>/new`, `POST /admin/<table>` | Create record. |
| `GET /admin/<table>/<id>/edit`, `POST /admin/<table>/<id>` | Update record. |
| `POST /admin/<table>/<id>/delete` | Delete record. |
| `GET /admin/queue` | Queue dashboard (mounted automatically when `[queue]` is configured). |

## Safety

- **`guard` is required.** `admin.mount` refuses to run without `guard = function(ctx) ... end`.
  Every route runs it first and returns a `403` [problem document](error-responses.md) on denial.
- **CSRF.** All state-changing forms include `_csrf`, and no inline JavaScript (`onsubmit`, etc.) or
  inline `<style>` is emitted, keeping strict CSP compatibility.
- **Hidden & readonly columns.** Columns named `password`, `password_hash`, `hashed_password`,
  `secret`, `api_key`, `api_token`, `access_token`, and `refresh_token` are hidden by default.
  Fields marked `hidden = true` or `readonly = true` in `resources/<name>.toml` (or via
  `opts.hidden` / `opts.readonly`) are excluded from forms, mass assignment, and search.
- **HTML escaping.** Every cell and form value is HTML-escaped.

## Data Sources (SQL, MongoDB, and Custom)

`ob:admin` operates through the `admin.sources` interface (`name`, `label`, `primary_key`, `fields`,
`list`, `count`, `get`, `create`, `update`, `delete`, `options`):

- **SQL (`ob:db`):** pass a table model directly to `admin.mount` (wrapped via `admin.sources.from_sql`).
- **MongoDB (`ob:mongo`):** pass a collection directly (wrapped via `admin.sources.from_mongo`).
  Declared fields come from `resources/<name>.toml`, undeclared fields are discovered from a sample
  document, `_id` is shown as text, and nested objects are edited as JSON.
- **Custom / in-memory:** pass any table implementing the interface, or build one with
  `admin.sources.from_memory({ name = "...", fields = { ... }, rows = { ... } })`.

## Resource Metadata & Foreign Keys

When `resources/<name>.toml` exists, `ob:admin` automatically applies:

- `[admin]` `list`, `search`, `filters`, `order`, `per_page`
- Field `hidden`, `readonly`, `one_of` (rendered as `<select>`), and `references`
- **Foreign keys (`ref=`):** when the referenced table is also mounted in `admin.mount`, the field
  renders as a `<select>` dropdown showing record labels (up to 100 rows) and displays those labels
  in list views instead of raw IDs.

## Themes & `[admin]` Configuration

Configure the look in `config.toml`:

```toml
[admin]
theme  = "auto"     # "silk" (light), "sunset" (dark), or "auto" (prefers-color-scheme)
accent = "#2563eb"  # optional CSS color for --orb-accent
title  = "My Admin" # optional navbar title
```

The stylesheet is embedded inside the `ob` binary (< 10 KB) and works completely offline with zero
CDN requests.

## Queue Page

When `[queue]` is configured in `config.toml`, `ob:admin` mounts `/admin/queue` behind the same
`guard`. It displays waiting/running/failed/done counts, lists failed jobs with their error
messages, and provides CSRF-protected pause, resume, retry-all, and discard-all actions.

## Decision Record: CRDT / Real-Time Collaborative Admin (No-Go)

Real-time CRDT-style multi-user editing in `ob:admin` was evaluated and marked **No-Go** before 1.0:

- **What it would add:** live field-level conflict resolution when two operators edit the exact same
  record simultaneously.
- **Cost:** CRDT state storage per record, WebSocket sync protocol, client-side JS runtime inside
  the admin (breaking the zero-JS/strict-CSP design), and complex conflict semantics with SQL
  constraints and unique indexes.
- **Decision:** keep `ob:admin` server-rendered, zero-JS, and predictable. Operators needing
  concurrent collaboration on domain records can build dedicated pages with `ob:broadcast`.
