# Upgrade guide

Each section below covers one minor version of Orbita and lists the changes you need
to make to your application when you upgrade to it.

## How to read this guide

- **Before 1.0**, a new minor version (for example `0.6.0`) may change the framework's
  public API. Patch releases (for example `0.5.1`) never require changes to your
  application.
- Each change is rated by how likely it is to affect you:
  - 🔴 **Breaking** — you almost certainly need to change something.
  - 🟡 **Likely** — you probably need to change something, if you use the affected feature.
  - 🟢 **Optional** — you can adopt it, but nothing breaks if you don't.

<!-- surface-hash: 8afb51214c8e3b91 -->

> The line above is a checksum of `tests/snapshots/surface.txt`. `cargo test --test upgrade_contract`
> fails when the surface changed and this line did not: change the line **after** writing the
> `UPGRADE.md` section that describes the change (or after deciding it needs none).

## Upgrading

```bash
# 1. Read the section below for the version you are moving to.
# 2. Update your dependency or reinstall the binary.
cargo install --git https://github.com/k-wrk/Orbita.git --tag v<new version> orbita-cli
#    or download the archive from the release page and replace `ob`

# 3. Check your project against the new version.
ob doctor && ob lint && ob fmt --check

# 4. Run your tests.
ob test
```

`ob doctor` reports configuration problems, pending migrations and dependency drift, so it
is the fastest way to find out whether an upgrade affected you. `ob lint` and
`ob fmt --check` catch syntax and layout drift.

---

## 1.1.1

### 🟢 Project-aware `ob --version` and clean `ob run dev` exit

Nothing breaks.

- `ob --version` inside a project with `ob.lock` now reports the project's pinned version instead of the global binary's version.
- Exiting `ob run dev` in TUI mode no longer leaves extra blank lines in the shell.

---

## 1.1.0

### 🟢 Router middleware leak fix, `mail.send` custom headers, and polished `ob dev` TUI

Nothing breaks.

- **`ob:router` middleware chains** now run through pure Luau closures, preventing Lua reference accumulation under continuous load. Development stack traces may include `ob:router` frames.
- **`mail.send`** accepts an optional `headers = { [string]: string }` table across `smtp`, `resend`, `log`, and `fake` drivers (with validation against CR/LF injection and reserved headers).
- **`ob run dev`** features a redesigned bordered TUI with per-tab command headers and `c` to clear the active tab.

---

## 1.0.0

### 🟢 First stable release & security hardening

Nothing breaks for standard applications. Two security tightenings may affect edge cases:

- **🟡 `ob:cache` now enforces `--allow-read`/`--allow-write` (SQLite) and `--allow-net` (Redis).** If you run with explicit permission flags, include `--allow-read`/`--allow-write` for your SQLite cache directory or `--allow-net` for your Redis host.
- **🟡 `expires_in` fields in generated resource routes are now server-managed.** Clients can no longer override `expires_at` via `POST` or `PUT` payloads; re-run `ob resource apply` if you want existing generated routes updated.
- **🟢 `http.fetch` blocks DNS rebinding and HTTPS-to-HTTP redirect downgrades** automatically, and TLS connections now participate in graceful shutdown.

---

## 0.9.27

### 🟢 Unified `ob run`, async `ob:mongo`, and security hardening

Nothing breaks.

- `ob run` without arguments lists both `[scripts]` from `ob.toml` and custom commands in `src/commands/`, and `ob run <command> --flags args` executes custom commands directly (`ob cmd` and `ob tasks` keep working).
- `ob:mongo` ORM and query/update/delete builders now yield the Lua VM while MongoDB responds.
- Security hardening across agent mode, custom command path resolution, `ob:admin` CSRF/sort/filters, `router.rate_limit`, multi-worker relay, and `ob:db` `:where_in()`.

---

## 0.9.26

### 🟢 Redis rate limit: connections kept, and a silent Redis no longer holds requests

Nothing to change. `router.rate_limit` with `store = "redis"` now keeps up to 16 connections between requests and,
when Redis does not answer, follows `on_error` after at most 3 seconds, then skips Redis for a second before trying again.
MySQL statements in a request handler now yield the worker while the database answers, as PostgreSQL's do; results and
errors are the same.
The Redis cache and queue now give up on a Redis that never answers (connect, read and write are capped) with an error
instead of waiting for ever.

## 0.9.25

### 🟢 Colors on every command, and `--color`

Output on a terminal is now painted by every command, and `ob --help` has colors and examples. A pipe, a redirected
file and `--json` stay plain, so scripts are not affected. If a log viewer shows `[32m` instead of colors, use
`--color never` or `NO_COLOR=1`. `ob tree` and `ob self list` take `--json`. New command `ob completions <shell>`.
A failed `to_equal` in `ob test` now reads `expected: ...` / `received: ...` (a script that matched the old text `tables/values are not equal` must follow). See
[Doctor & routes](docs/tooling/doctor-and-routes.md).

## 0.9.24

### 🟡 An incomplete TLS setting is now an error

`[server] tls_cert` without `tls_key` (or the reverse), `tls = { cert = "..." }` without `key`, a misspelled field
(`certificate`) or `tls = false` used to start the server on plain HTTP without a word. They now stop it with a message
that says what is wrong. If your app relied on that by accident, remove the setting or complete it. A valid pair is
unchanged. `router.rate_limit` with an unparsable `redis_url` is an error too, instead of a limit that never applies.

## 0.9.23

### 🟡 `@if` or `@for` inside an HTML tag is now an error

`<input type="checkbox" @if (done) { checked } />` was never supported: the compiler copied it into the page as loose
text and the browser dropped the attribute. It is now a template error that says what to write. If a page of yours
did this, it answers `500` until you change the tag to `:checked="done"` (see [Templates](docs/fullstack/templates.md)).

### 🟢 `on_delete` for foreign keys

A resource field with `references` can say `on_delete = "cascade"` (or `set_null`, `restrict`). The migration gets `ON DELETE ...`; delete the parent and the database removes the children. Existing resources are unchanged until you add it, and `ob resource apply` writes the change as a migration.

### 🟢 A language per request

New `router.locale`, `t()` in templates and `ctx.page` in layouts. Nothing changes until you use them. One detail: `i18n.t` now tries the whole key before reading it as a path, so a key that is both a flat entry and a path takes the flat entry. See [Languages](docs/stdlib/i18n.md).

### 🟢 Islands redraw by patching

Faster and gentler: focus, selection and transitions survive a redraw. Islands that rebuilt the DOM by hand inside `onClick` handlers are unaffected; one that kept a reference to an element across redraws now keeps it valid.

### 🟢 Nested membership

`[membership.via]` lets a resource take its role from the parent of its parent (a subtask from the project of its task). Resources without it are unchanged. See [Resources](docs/tooling/resources.md).

### 🟢 Island lifecycle: `ref`, `onMount`, `onCleanup`

New in the island runtime; nothing changes for islands that do not use them. `mount()` returns an `unmount()` function instead of nothing. See [JavaScript target](docs/fullstack/js-target.md).

### 🟢 Smaller fixes

`ob test --coverage` now includes route files and leaves test files out, so the percentage changes. `[storage] root` and `[mail]` read `config.test.toml`. New: `router.rate_limit` option `methods`, lint `W009`.

One-line functions and `style` tables compile in islands; a route with only `load` can redirect; `[mail]` placeholders
are expanded; `kill` on `ob run <script>` reaches the script. Nothing to change in your code.

## 0.9.22

### 🟢 `ob:broadcast` crosses workers

With `workers > 1`, a message published with `broadcast.to(...)` now reaches the clients of every worker, and presence
lists are shared. Before, only the clients of the worker that ran the route received it. Nothing to change in your code;
the `workers = 1` advice for realtime servers no longer applies. `broadcast.to` still returns the subscribers of its own
worker, and a message now takes one extra hop through the parent. See [Workers](docs/runtime/cluster.md).

## 0.9.21

### 🟢 The agent kit says "generate first, edit second"

The `AGENTS.md` that `ob init` writes and the `writing-orbita-apps` skill list the generators and say what to do after one runs. An existing `AGENTS.md` is never rewritten; `ob agent skills --update` brings the skill to a project that already has them.

### 🟢 Agent mode and an audit log (optional)

`ORBITA_AGENT=1`, or `[agent] mode = true` in `ob.toml`, turns on agent mode: permissions come from `[permissions]` alone
(no `--allow-*` flag, no `allow_all`, no network unless `net` is listed, writes only inside the project) and every `ob`
command appends one line to `storage/logs/agent.log`, which `ob agent log` shows. Without the mode nothing changes. See
[Agent mode and the audit log](docs/guides/agent-mode.md).

## 0.9.20

### 🔴 `ob init --agent-init` was removed

It was deprecated in 0.9.19. It now fails and names `ob init --agent`; replace it in scripts (`ob init --agent` writes only
`AGENTS.md` in an existing project, and a new project gets the file by default).

### 🟢 Mongo resources get `?q=`

`ob resource apply` regenerates the list route of a Mongo resource with the free-text search the SQL ones already had
(`GET /api/v1/notes?q=text`). Nothing changes until you run it.

### 🟢 PostgreSQL: prepared statements are kept, the pool size is yours, `workers = "auto"`

Each PostgreSQL connection now keeps the statements it has prepared, so a route that repeats the same SQL no longer pays a
round trip to prepare it each time. The pool is now 16 connections per worker (it was 4): with several workers, check the PostgreSQL `max_connections` (100 by default). It can be changed with `?pool=8` in the URL or
`ORBITA_DB_POOL`, and `workers = "auto"` (or `ORBITA_WORKERS=auto`) starts one worker per CPU. In a request handler, every PostgreSQL
statement (`db:exec`, `db:query`, `db:query_one`, the table methods and the query builders) now lets other requests run
while the database answers; nothing in your code changes. New: `db:batch({ { sql, params }, ... })` sends several
statements to PostgreSQL in one round trip (see the scaling guide). With several workers, each worker now runs the async runtime on its share of the CPUs (CPUs divided by workers, at least one thread) instead of one thread per CPU; set `TOKIO_WORKER_THREADS` to keep another number.

### 🟡 The access log arrives in batches when stdout is not a terminal

When the output goes to a pipe, a file or a container's log driver, the request log is written every 50 ms and when the
server stops, not once per request. Nothing is lost on a normal stop; a process killed with `SIGKILL` can lose the last
50 ms of lines. On a terminal each line still appears at once. `ORBITA_ACCESS_LOG_BUFFER=off` goes back to a write per request.

### 🟡 Realtime with several workers: channels belong to one worker

`ob:broadcast` was delivering nothing over a WebSocket (a subscriber got its `subscribed` answer and no message after it);
that is fixed. Channels, subscribers and presence live in the memory of one process, so with `workers > 1` a message
published in one worker reaches only the clients connected to that worker (measured: 24% to 33% with four workers). Run a
realtime server with `workers = 1` until messages cross workers.

### 🟢 Workers are supervised

With `workers > 1` the parent restarts a worker that exits, with the same `ORBITA_WORKER_ID`, with pauses that grow while it
keeps crashing, and gives up on one that dies five times in ten seconds. Settings: `ORBITA_WORKER_RESTART_LIMIT`,
`ORBITA_WORKER_RESTART_WINDOW`, `ORBITA_WORKER_BACKOFF_MS`, `ORBITA_SHUTDOWN_TIMEOUT`. `ORBITA_HANDLER_TIME_LIMIT=<seconds>`
ends a handler stuck in a loop with a `504` (off by default). See [Workers](docs/runtime/cluster.md).

## 0.9.19

This version also carries what was planned as 0.9.18 (there is no 0.9.18 release): it comes first below, and it
changes behaviour, so read it.

### 🔴 `ctx:validate` returns typed values

A field whose rules include `integer` or `number` is now a Lua number, and one with `boolean` is a boolean. Before,
every value was text. There is no switch to keep the old behaviour.

```lua
-- before
local data = ctx:validate({ qty = "integer" })
local qty = tonumber(data.qty)        -- text in, number out
if data.qty == "0" then ... end        -- compares text

-- after
local qty = data.qty                   -- already a number
if data.qty == 0 then ... end
```

`tonumber(data.qty)` still works. A comparison against a string silently becomes false: search your handlers for
`data.<field> ==` on fields declared `integer`, `number` or `boolean`. Fields with no typed rule are unchanged.
Generated resource routes keep working: boolean fields are now checked with the `boolean` rule, and the generated
code accepts both a boolean and the old text.

### 🟡 Database commands ask first, or need `--yes`

The `justfile` and `infra/dev.sh` that `ob init` wrote call `ob db migrate`: on a terminal they now ask too.
`ob db prepare` also records seeds, so a later `ob db seed` skips them. A seed that fails midway is not recorded.

`ob db migrate`, `rollback`, `prepare`, `seed` and `ob resource apply` now print the target and what will change.
On a terminal they ask for a `y`. **Without a terminal and with the `CI` environment variable unset they refuse**
and say so in one line. A deploy script, a container entrypoint or a Makefile that runs one of them must add `--yes`
(`ob db migrate --yes`). Pipelines that set `CI` (GitHub Actions, GitLab CI and most others do) need no change.
A command with nothing to do (no pending migration, no seed due, a resource up to date) never asks.

Also new: `--dry-run`, a SQLite backup in `storage/backups/` before a migration (`--no-backup` to skip it) and
`ob db backup`.

### 🟡 `ob db seed` runs each seed once

`ob db seed` used to run the seed script every time. It now records each seed (`seeds/*.tyl`, in name order) and
skips one that already ran: the second run prints "Nothing to seed". If you ran `ob db seed` repeatedly to reset
development data, use `ob db seed --force`. A project that seeded before has nothing recorded, so the first
`ob db seed` after the upgrade runs the seed once more (make it safe to repeat). `ob db prepare` is unchanged.

### 🟢 More rules, rule codes and per-field messages

New rules: `min_value`, `max_value`, `boolean`, `url`, `uuid`, `date`, `datetime`, `slug`, `phone`, `pattern`, `same`,
`after`, `required_if`. `ctx:validate` returns a third value, `codes`, and takes an optional second argument with your
own messages. In `resources/<name>.toml`: `min_value`, `max_value`, `pattern`, `example`, `same`, `after`,
`required_if`, `messages` and more formats. A project that uses only the seven old rules behaves as before, apart
from the typed values above. See the [Validation guide](docs/guides/validation.md).

### The rest of 0.9.19

### 🟡 Pages that update

`?partial=name` and `ctx:render_partial("name")` answer with only the `data-live="name"` block, and
`/_orbita/live.js` is a bundled helper for `data-live-form`. A route that already used `?partial=` for its own
meaning gets the block instead of the page: rename your parameter if you had one. See the
[Pages that update guide](docs/guides/live-blocks.md).

### 🟢 Static files and `asset()`

Outside production `public/` is sent with `Cache-Control: no-cache` (it was one hour unless `--watch` was on), so a
browser asks again and gets a `304` when nothing changed. Replace a hand-written `?v=3` with `{{ asset('app.css') }}`;
`ob lint` now warns on the old form (`W004`). Nothing to do if you already used `asset()`.

### 🟢 Uploads

`ctx:upload` and `storage.inline` are new. Code that reads `ctx:files()` and checks `content_type` itself keeps
working, but that value is the client's claim: switch to `ctx:upload` for anything that matters. See
[Storage](docs/stdlib/storage.md).

### 🟢 `ob:time`

A new module. `locales/<locale>.toml` files may gain a `[time]` table (see `templates/locales/en.toml`); without
it English names are used. Nothing existing changes.

### 🟡 `ob test`: one database per test file

With migrations and a `:memory:` test database, every test file used to share one temporary database, so a row
inserted by one file was visible to the next. Each file now starts from a fresh copy of the migrated schema. A test
that relied on rows left by an earlier file must create them itself.

### 🟢 Testing realtime

`broadcast.connect` and `broadcast.collect_sse` are new. See the [testing guide](docs/guides/testing.md).

### 🟢 `ob g icon`

A new generator; nothing existing changes.

### 🟢 New lint warnings

`ob lint` reports `W005` to `W008` (see [Editor & quality](docs/tooling/editor-and-quality.md)). They are warnings:
`ob lint` still exits 0 when it finds only warnings.

### 🟡 Last line of `ob test` and `ob lint`

The text output of `ob test` and `ob lint` gained a last line ("Not verified:" /
"Not checked:"); a script that parses the last line of their output should read `--json` instead.

### 🟢 `--json` on `ob test`, `ob lint`, `ob db status`

See the [testing guide](docs/guides/testing.md).

### 🟡 The text request log and `ob run` messages changed

` info  <id>  GET    /path      200   3.4ms` replaces `[info] [<id>] GET    /path 200 3.4ms`, and `[watch] ...` became
` info  watch: ...`. A script that parses the text log should read the JSON format (`LOG_FORMAT=json`), which did not
change. `Orbita HTTP server listening on` is now `server listening on`.

### 🟢 `ob init` writes `AGENTS.md`; `--agent-init` is `--agent`

A new project now gets `AGENTS.md` unless you pass `--no-agent`; existing projects are untouched. Replace
`ob init --agent-init` with `ob init --agent` in scripts; an `AGENTS.md` that already exists is never overwritten (the old spelling `--agent-init` was removed in 0.9.20).

### 🟢 `ob agent ignore`

Writes ignore files for Gemini CLI and Aider and prints settings to paste for Claude Code and Copilot. Nothing changes
unless you run it.

### 🟢 `ob agent skills`

After `ob upgrade`, run `ob agent skills` to see how your agent skills differ from the new ones. Nothing is replaced
without `--update` and a yes. Skills written by older versions have no `orbita-version:` line and show as changed once.

### 🟡 `ob run dev` on a terminal opens a panel

If you want the plain output of `ob run dev` on a terminal, pass `--no-tui`. Scripts, CI and pipes are unchanged (a
pipe is not a terminal). See [Developer Experience](docs/runtime/dx.md).

---

## 0.9.17

### 🔴 `ob_sha256$` password hashes no longer verify

`crypto.verify_password` returns `false` for a hash in the old `ob_sha256$…` format (iterated SHA-256) and prints one
line on stderr. Nobody with such a hash can log in until the password is set again.
**What to do:** find them (`SELECT COUNT(*) FROM users WHERE password_hash LIKE 'ob_sha256$%'`) and send those
users a password reset; `crypto.hash_password` stores Argon2id.

### 🟡 Three deprecated names are now errors

Each raises an error that names the replacement, so a test or the first request finds it:

| Removed | Use |
| :--- | :--- |
| `router.rate_limit({ window_secs = 60 })` | `window = 60` or `window = "1m"` |
| `auth.jwt_sign(claims, secret, { expires_in = 3600 })` | `ttl = 3600` or `ttl = "1h"` |
| a route file that exports `loader` | export `load` |

### 🟡 ACME challenge serving is gone

`[server] acme_domain`, `acme_email` and `acme_cache_dir` no longer exist (an unknown key is a config error), and
Orbita no longer answers `/.well-known/acme-challenge/*`. **What to do:** let the reverse proxy, certbot or Caddy
handle the challenge and point `tls_cert` / `tls_key` at the certificate files they write.

### 🟡 `Model:delete(id)` is an error

`delete()` builds a query (`Model:delete():where(...):exec()`); given an argument it used to build a query that never
ran, so nothing was removed. It now raises an error that points at `destroy(id)`.

### 🟢 Contract changes

- `tests/snapshots/surface.txt` has a `[problem]` section (the keys of a problem+json document) and no longer lists
  names that start with `_` (private by convention): `ob:admin._config`, `_css`, `_css_etag` and `_resources`.
- `query:where_in` is listed in the frozen surface.
- The standard library overview marks each module stable or experimental (`ob:feature` and `ob:workflow` are experimental).
- Orbita is not published on crates.io: install with `cargo install --git`, the installers or a package manager.

---

## 0.9.16

### 🟢 Cargo package renamed to `orbita-cli`

The crate name in `Cargo.toml` is now `orbita-cli` (the library crate remains `orbita` and the
installed binary remains `ob`). Orbita is not published on crates.io: install with `cargo install --git`, the
installers or a package manager. Homebrew/Scoop/Winget manifests are generated from release `SHA256SUMS`.

---

## 0.9.14

### 🟢 Native TLS, Redis rate limiting, and optional Cargo features

- `[server]` now accepts `tls_cert`, `tls_key`, `acme_domain`, `acme_email`, and `acme_cache_dir`,
  and `http.serve` accepts `tls = { cert, key }`.
- `router.rate_limit` accepts `store = "redis"`, `redis_url`, `prefix`, and `on_error = "allow" | "deny"`.
- Source builds can omit unused drivers via `--no-default-features --features postgres,redis,...`
  (default builds still include every backend).

---

## 0.9.13

### 🟢 Project version lock and `ob upgrade`

`ob sync` and `ob self lock` record `[orbita] version` in `ob.lock` when `[project] orbita` is set,
`ob upgrade` lists breaking changes and moves the pin/lock, and `ob self prune` cleans unused
installed versions. Windows users can install with `irm https://k-wrk.github.io/Orbita/install.ps1 | iex`.

---

## 0.9.12

### 🟢 `ob:admin` graduated from experimental

`ob:admin` now supports `admin.sources` (SQL, MongoDB, memory, custom wrappers), reads
`resources/<name>.toml` automatically, serves offline themes (`silk`, `sunset`, `auto`) at
`<base>/assets/admin.css`, renders FK `<select>` dropdowns, and exposes `/admin/queue`. Existing
`admin.mount(app, { db = conn, models = { ... } })` calls keep working unchanged.

---

## 0.9.11

### 🟢 Resource `[membership]`, `expires_in`, and `src/app.tyl`

- Resources can declare `[membership]` for per-parent roles and `expires_in` on `datetime` fields
  (pruned by `ob db prune`).
- `ob:db` queries gain `:where_in(column, list)`.
- New `ob init --web` scaffolds build the app in `src/app.tyl`; existing projects are untouched.

---

## 0.9.10

### 🟡 `ob test` applies `migrations/` automatically

When `migrations/` contains `.sql` files, `ob test` now applies them once before the first test file.
If your test files create the same tables manually with `CREATE TABLE` (without `IF NOT EXISTS`),
pass `ob test --no-migrate` or let the migrations create the schema.

### 🟢 Async pages, streaming SSE, and derived network permissions

- File-based page routes (`load`, `action`, `_layout`, `_error`, `_404`) and `app:handle` now run
  asynchronously.
- `ctx:sse(fn, opts)` streams live Server-Sent Events with keep-alive and disconnect cancellation.
- Omitting `[permissions].net` in `ob.toml` derives the minimal host allowlist from `config.toml`;
  explicit `net = [...]` always takes precedence.

---

## 0.9.9

### 🟡 Queue drivers enforce `--allow-net`

The `redis`, `rabbitmq`, and `sqs` queue drivers now check `permissions.check_net` before connecting,
matching `ob:db`, `ob:mongo`, and `http.fetch`. If you run a worker or app with a restricted
`--allow-net=<hosts>` allowlist, include the broker host.

### 🟢 `ob:admin` hides sensitive columns by default

Columns named `password`, `password_hash`, `secret`, `api_key`, `api_token`, `access_token`, or
`refresh_token` are no longer shown or editable in `ob:admin` by default. You can also pass
`hidden = { table = { "col" } }` and `readonly = { table = { "col" } }` to `admin.mount`.

---

## 0.9.8

### 🟡 `[cache]` in `config.toml` is applied

`[cache]` (and `CACHE_DRIVER`, `REDIS_URL`) used to be read and ignored, so the cache stayed in memory
unless your code called `cache.use(...)`. It is applied now. If your `config.toml` says `driver = "sqlite"`
or `"redis"`, the cache and everything stored in it (sessions of `ob g auth`, rate limits) really moves
there, and a wrong value is an error. If you did not mean it, set `driver = "memory"` or delete the
section. Sessions in a persistent cache survive a restart, so people stay signed in.

### 🟢 Pin the Orbita version

Add the version your project runs on to `ob.toml`:

```toml
[project]
orbita = "^0.9.8"
```

From then on `ob` hands each command to an installed version that satisfies the pin, or tells you to
`ob install <version>`. Projects without the section behave as before. See
[One Orbita version per project](https://k-wrk.github.io/Orbita/guides/versions/).

### 🟢 Everything else

Handlers that wait (the disk, the network) work behind `router.csrf()`, `rate_limit`,
`security_headers`, `cors`, `metrics` and `require_signed`, `multipart/form-data` forms pass the CSRF
check, and the `req` of an `ob:broadcast` authorizer has `headers` and `cookies`. Nothing to change.

## 0.9.7

### 🟡 The console access line and request ids changed

The line the server prints for each request is now `[info] [01J9Z3K8M2Q4R6T8V0W2X4Y6Z8] GET    /items 200 3.4ms`
(the old one ended in `request_id=...`), and the ids Orbita generates are ULIDs of 26 characters instead of
32 hex characters. If a script, a log shipper rule or an alert parses the text line, read the id from the
brackets. Nothing changes if you use JSON logs (production, or `LOG_FORMAT=json`): the fields are the
same, and so are the `X-Request-Id` header and the `request_id` of problem documents. An id your proxy
sends in `X-Request-Id` is kept as it is.

### 🟢 Everything else

Resources are new: `resources/<name>.toml`, `ob g resource` and `ob resource diff|apply` do nothing to a
project that does not use them. Your hand-written models, routes and migrations are not touched. To move
an existing model under a resource file, create the resource with the same table name and fields, run
`ob resource diff` (it will propose `CREATE TABLE IF NOT EXISTS`, which is harmless on a table that
exists) and keep your own code in `model.tyl` and `routes.tyl`.

## 0.9.6

### 🟡 The queue moved to new tables

`ob:queue` stores its jobs in `_orbita_queue_jobs` (and `_orbita_queue_state`, `_orbita_queue_locks`),
in the application's database, instead of the SQLite-only `_orbita_jobs`. The 0.9.5 API
(`queue.open()`, `q:push`, `q:process_once`, `q:stats`) still works, but it reads and writes the new
tables, so jobs still waiting in `_orbita_jobs` are not seen. Let them run (or clear them) **before you
upgrade**, for example with the old version's `q:process_once` until `q:stats()` shows nothing pending.
Then, at your pace, replace `q:push` with `queue.dispatch`, the polling `cron.every` loop with `ob worker`,
and read [Background jobs in production](https://k-wrk.github.io/Orbita/guides/background-jobs/).

A queue on PostgreSQL or MySQL is now shared by every instance (it followed SQLite before). Dispatching
inside `db:transaction` now waits for the commit. `ob db migrate --generate` ignores every `_orbita_*`
table. New projects get `src/jobs.tyl`, `src/worker.tyl` and `just worker`; existing ones do not need them.

## 0.9.5

No breaking changes. The server now prints one access line per request on stdout (`ORBITA_ACCESS_LOG=off` turns it off); log shippers will see it next to your own `ob:log` lines.

## 0.9.4

No breaking changes. Date, numeric, JSON and UUID columns that read as `nil` (PostgreSQL) or as a debug dump (MySQL) now return text.

## 0.9.3

No breaking changes.

## 0.9.2

No breaking changes. `ob db migrate` may wait for another instance (`ORBITA_MIGRATION_LOCK_TIMEOUT`).
Scaffolds should add `storage/*.migrate.lock` to `.gitignore`. On PostgreSQL, text values for numeric
columns are now converted instead of failing with a 500.

---

## 0.9.1

### 🟡 Validation messages are English

`ctx:validate` returned fixed Portuguese text and ignored `[app] locale`. It is English now.

To keep the previous text exactly:

```bash
ob g locale pt-BR
```

```toml
# config.toml
[app]
locale = "pt-BR"
```

For a compiled binary add `locales/**` to `[embed]` in `ob.toml`. Code that compared the message
text (tests, front ends) must be updated; the keys of the errors table are the field names, unchanged.

### 🟡 Production needs a 32-character `APP_SECRET` when `ob:auth` is used

An app that loads `ob:auth` refuses to start in production unless `APP_SECRET` is set with at
least 32 characters. `ob doctor` reports it before you deploy.

```bash
export APP_SECRET=$(openssl rand -hex 32)
```

A new secret invalidates tokens and sessions signed with the old one. Apps that do not use
`ob:auth` are not affected. `ob lint` now warns (`W003`) about a secret written as a literal in code.

### 🟡 `ob test` uses the `test` environment

Add the profile to existing projects so the tests stop writing to your development database:

```toml
# config.test.toml
[database]
url = ":memory:"
```

`ob test --reset` now needs a database whose name contains `test`; rename the target
(`storage/suite.db` becomes `storage/suite_test.db`).

## 0.9.0

### 🔴 Breaking

None. Everything below keeps working; nothing was removed.

### 🟠 Look at it now

- **`auth.jwt_sign(payload, secret, { ttl = "24h" })` used to issue tokens that never expire.** The
  duration string was dropped. It is fixed, but **tokens already issued without `exp` stay valid**:
  rotate `APP_SECRET` if that matters. A `ttl` that cannot be read (`"soon"`, `-5`, `true`) is now an
  error instead of a silent non-expiring token.

### 🟡 Likely

- New deprecation warnings (removed in 2.0): the `jwt_sign` option `expires_in` (use `ttl`), the
  `loader` export of a route file (use `load`), and legacy `ob_sha256$` password hashes (re-hash on
  login with `crypto.needs_rehash`). See `docs/guides/deprecations.md`.
- The `--api` scaffold dropped `price` on create. If you copied its route, add
  `price = "number|min:0"` to the `ctx:validate` rules.

### 🟢 Optional

- `ob:admin` (experimental), `Table:columns()`, the task guides, and docs checks in `cargo test`.

---

## 0.8.0

### 🔴 Breaking

- **Invalid configuration now stops the app.** `ob run`, `ob test`, `ob routes`, `ob db ...`,
  `ob console` and `ob cmd` refuse to start when a built-in section (`[app]`, `[server]`,
  `[database]`, `[mongo]`, `[cache]`, `[mail]`, `[storage]`, `[log]`) has an unknown key, a value of the
  wrong type, or when a `config*.toml` file is not valid TOML. Before, these fell back to defaults
  silently. **To migrate:** run `ob config show` (or `ob doctor`), fix every problem it names, and
  delete misspelt keys. Custom sections such as `[features]` are unaffected.
- **Framework errors are `application/problem+json` for API clients.** 404, 405, 500, CSRF and
  signed-URL 403, 429, 413 and 408 answer `{type, title, status, detail, instance}` when `Accept`
  includes `application/json`, or `Accept` is missing or `*/*` and the path is under `/api/` or the
  body is JSON. **To migrate:** clients that parsed the old bodies must read the new members: the
  signed-URL 403 `error` is now `code`, and the development 500 JSON `error` is now `detail`
  (`kind`, `file`, `line` are unchanged). Browsers (`Accept: text/html`) see no change.

### 🟡 Likely

- `router.rate_limit({ window_secs = N })` now really sets the window (it used to be ignored and the
  default window applied) and prints a deprecation warning. Rename it to `window`.

### 🟢 Optional

- `GET /_orbita/health` and `GET /_orbita/ready` exist in every app; use them for container and
  Kubernetes probes in place of hand-written `/healthz` routes.
- `ob db prepare`, `ob test --database <url> [--reset]`, `ob config show`, `ctx:problem(...)`,
  `ob.deprecate(...)`.

---

## 0.7.0

### 🟢 Optional

- `ob docs <topic>` now prints the complete guide for a topic instead of a summary, and every
  guide is reachable by path (`ob docs stdlib/db`) or unique file name (`ob docs testing-guide`).
  `ob search` covers all guides instead of ten summaries. The binary grows by about 350 KB.
  (An earlier version of this file listed this under 0.6.0; it was not in that release.)
- **`ob g model Post title:string age:integer`** writes a model, a migration for your configured
  database and a passing test. `ob g` gains a subcommand; existing subcommands are unchanged.
- **`ob db migrate --generate [--name <name>]`** writes a migration from the difference between your
  `conn:table(...)` models and the database. It is opt-in: plain `ob db migrate` behaves exactly as
  before, and `--generate` never applies anything.
- **New scaffolds** (`ob init --web` / `--api`) include a `justfile`, `docker-compose.yml`,
  `infra/dev.sh`, `config.dev.toml`, a README, `docs/decisions.md` and four agent skills under
  `.agents/skills/`. Existing projects are not touched. To adopt them, run `ob init --web` (or
  `--api`) in the project: it only creates files that do not exist yet.
- The `--web` scaffold's `ob.toml` now allows `127.0.0.1:5433`, `:6380` and `:27018` for the
  development containers. Add them to `[permissions].net` if you want `just up` to work in an
  older project.

---

## 0.6.0

### 🟢 Optional

- `ob.lock` gains an optional `modes_sha256` per package. Run `ob sync` once and commit the
  updated lockfile; older `ob` versions ignore the field.

### 🟡 Likely

- **`ob fmt` output changed** for callbacks inside call arguments (one indent level instead of
  two). Run `ob fmt` once and commit.
- **`require()` rejects `..` and absolute paths that do not resolve next to the calling file.**
  Relative requires (`./x`, `../x`) are resolved against the calling file first, so normal
  code is unaffected.

- **`ob:sqlite` error messages changed.** `ob:sqlite` and the SQLite backend of `ob:db` now share one
  query implementation. Errors read `ob:sqlite prepare: … (SQL: …)` / `ob:sqlite query: …` /
  `ob:sqlite row: …` instead of `sqlite.query prepare: …`. Only code that matches the old
  message text is affected; results, types and writer/reader routing are unchanged.

### 🔴 Breaking

- **Minimum Rust version is now 1.94.1** (was 1.85), required by the patched `mongodb`.
- **`router.cors` rejects unknown options** with an error instead of ignoring them.
  If you passed a misspelt option, fix it. `origins = { ... }` now works as documented.
- **`[embed]` patterns that match files outside the project root are skipped** (with a warning).
- **`http.fetch` fails on bodies over 10 MiB** and has a 60 s total timeout.

*Documentation and diagnostics. No public API changes.*

### 🟢 Optional

- `ob search <query>` searches every bundled guide. Previously it searched only twelve
  summaries, so it may now return additional, more relevant results.

### 🟢 New commands

- `ob doctor [--json] [--strict]` — checks configuration, production secrets, database
  reachability, pending migrations and dependency drift. Exits non-zero when a check fails.
- `ob routes [file] [--json]` — prints the routing table. It runs your entry point with
  `http.serve` disabled, so top-level code executes but nothing listens on a port.

---

## 0.5.0

*This is the first version the guide covers: there is nothing earlier to upgrade from.* What 0.5.0
introduced (the `ob:db`, `ob:cli`, `ob:cache`, `ob:auth`, workflow, queue, storage and mail modules,
TOML profiles and `ob build --compile`) is listed in the [changelog](CHANGELOG.md). An application written
before 0.5.0 should be treated as new: read the guides, not this page.

---

## Breaking changes in this cycle

### CSRF tokens are now required for JSON requests

The CSRF check used to be skipped for any request whose `Content-Type`
contained `application/json`. The content type is chosen by the client, and
`text/plain; application/json` is still a CORS-simple request that needs no
preflight — so the whole defence could be skipped by a third-party site.

**What to do if your app breaks:** send the token.

```lua
-- Server-rendered form: already works, nothing changes.
<input type="hidden" name="_csrf" value="{{ ctx.csrf_token }}" />

-- fetch() from an island or an inline script:
fetch("/issues/42/close", {
  method: "POST",
  headers: { ["X-CSRF-Token"]: csrfToken, ["Content-Type"]: "application/json" },
})
```

`csrfToken` is a global binding published by the client runtime, which reads it
from the `<meta name="csrf-token">` tag — the web scaffold now includes that
tag in its layout. If you have your own layout, add it:

```html
<meta name="csrf-token" content="{{ ctx.csrf_token }}" />
```

For a **stateless API** authenticated with a bearer token, there is no session
cookie for a cross-site attacker to ride on, so those requests are exempt
automatically when they carry an `Authorization: Bearer …` header. For webhooks
and other machine-to-machine routes, exempt the prefix:

```lua
app:use(router.csrf({ exempt = { "/api/", "/webhooks/" } }))
```

### `ctx:redirect()` only accepts relative paths by default

A redirect to another host (`//evil.com`, `https://evil.com`) is an open
redirect. Absolute URLs pointing at the application's **own** host are still
accepted; to redirect somewhere else, opt in:

```lua
ctx:redirect("https://payments.example/return", { allow_external = true })
```

### A component that returns a string is now escaped

A string returned by a component is rendered as text. To emit markup, say so:

```lua
return html.raw("<b>bold</b>")
```

`ob lint` reports this as **W002**. Components built with `html.template(...)`
are unaffected — they return a vnode, not a string.

---

## 1.0.0

*Not yet released.*

See the [roadmap](ROADMAP.md) for what is planned.
