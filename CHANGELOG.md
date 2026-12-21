# Changelog

All notable changes to Orbita are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

> **Before 1.0** — a minor version (e.g. `0.6.0`) may change public APIs. A patch
> release (e.g. `0.6.1`) never requires changes to your application. Every breaking
> change is called out in these notes.
>
> **From 1.0** — semantic versioning is guaranteed: `1.1.0` adds, `1.0.1` fixes,
> `2.0.0` breaks.

## [Unreleased]

## [0.9.27] - 2026-12-20

### Added

- **Unified `ob run` for scripts and custom commands.** Running `ob run` with no arguments lists both `[scripts]` from `ob.toml` and custom commands from `src/commands/`. Running `ob run <name> [--flags] [args...]` resolves files, `[scripts]`, and `src/commands/<name>.tyl` in order and forwards flags and arguments directly in `ob.args` / `ob:cli`. `ob cmd` remains supported as an alias.
- **Dedicated `Scripts & Custom Commands (ob run)` documentation page** (`docs/tooling/commands.md`).

### Changed

- **MongoDB yields the Lua VM while the database answers (DB-MO-01).** `ob:mongo` ORM, query/update/delete builders, and `ping()` now run asynchronously on blocking threads via `call_async`, matching PostgreSQL and MySQL so other requests continue advancing while MongoDB responds.
- **Self-contained identity across CLI, code, and docs.** Removed comparisons and references to third-party frameworks from CLI help text, source comments, README, guides, stdlib reference, SVG diagrams, and blog posts.
- **Reorganized documentation navigation and typography.** Restructured `zensical.toml` into task-oriented top-level sections (**Get Started**, **CLI & Tooling**, **TypeLua**, **Web & Fullstack**, **API (`ob:*`)**, **Production**, **Blog**) with section headers and `Plus Jakarta Sans` + `JetBrains Mono` typography.

### Security

- **Agent-mode & CLI hardening.** `permissions_or_allow_all` (`ob run`, `ob cmd`, `ob console`) and `ob db` runtime helpers now enforce `agent_mode::permissions(cwd)` when agent mode is active; `resolve_custom_command` rejects path traversal and symlink escapes outside `src/commands/`; `agent_mode::inside_project` canonicalizes symlinks and refuses symlinked `agent.log`; `windows_cmd_escape` rejects `\r`/`\n`/`\0` and fixes quoting; toolchain URL overrides enforce `https://` (loopback allowed for tests) and `install.ps1` validates `ORBITA_VERSION`; `ob self prune` checks directory metadata before `remove_dir_all`.
- **Web, Admin, Rate Limit & Relay hardening.** `ob:admin` enforces defense-in-depth same-origin / `Sec-Fetch-Site` CSRF checks on POST mutations when `router.csrf()` is not mounted, allowlists `?sort=` against visible columns, and rejects `hidden` fields in `admin.filters`; `router.rate_limit` validates `X-Forwarded-For` as `IpAddr` and caps in-memory buckets (65,536); `partial_response` sets `X-Content-Type-Options: nosniff`; multi-worker `relay.rs` adds a 2s handshake timeout, 128-connection cap, 4 MiB frame cap, and constant-time token comparison; `ob:db` `:where_in()` caps lists at 10,000 items; `ob:cache` redacts Redis credentials in error messages.

### Fixed

- **`CI=1` confirmation guard under a PTY.** `db_guard::proceed()` now checks `yes || in_ci()` (accepting only truthy `CI` values `1`/`true`/`yes`/`on`) before `stdin().is_terminal()`, preventing unattended migrations from blocking on an interactive prompt inside a pseudo-terminal.

## [0.9.26] - 2026-12-19

### Changed

- **The Redis rate limit keeps its connections** (up to 16 idle) instead of opening one per request; a connection closed by the server is replaced once.
- **A Redis that does not answer no longer holds requests**: connecting is capped at 3 s, reads and writes at 2 s, and after a failure the limit skips Redis for 1 s and follows `on_error` at once. At most one stuck connection attempt stays behind.
- **MySQL lets other requests run while the database answers** (DB-MY-01): in a request handler, `db:exec`, `db:query`, `db:query_one`, `db:batch`, the table methods and the query builders await the statement on a blocking thread instead of holding the worker's VM, as PostgreSQL does since 0.9.20. A transaction still runs on one connection, start to finish. Tested against a real MySQL (overlapping waits, a transaction, the ORM and `db:batch`); no benchmark yet.
- **The Redis cache and the Redis queue no longer wait for ever** on a Redis that accepts the connection and says nothing: connecting is capped (7 s for the cache, 12 s for the queue) and so is every read and write (5 s and 10 s).
- **`did you mean` for a mistyped file**: `ob run`, `build`, `routes`, `worker`, `lint`, `fmt` and `test` suggest the file next to it with almost the same name (`src/mian.tyl` → `src/main.tyl`).
- **`ob test` shows `[3/10] file` on a terminal** while several files run, wiped before each print. A pipe and `--json` see nothing.
- **A panic writes the buffered access log** (PERF-08); `SIGKILL` still loses the last 50 ms, which no program can prevent. The 50 ms interval stays.
- **The home page of the docs** drops the Fullstack Guide button and keeps its three facts on one line.
- **The release workflow can warm its build cache** (weekly, or on demand without a tag), so a tag no longer compiles every dependency from nothing.
- The README drops its `## Roadmap` table and its compatibility section: the changelog has every release, and the promise stays in `tests/snapshots/surface.txt` and `UPGRADE.md`.
- Tests: connections reused (`total_connections_received`), a Redis that never answers costs one wait.

## [0.9.25] - 2026-12-19

### Added

- **Colors and formatting on every command**, not only `ob test` and `ob doctor`: `ob --help` and each `--help` (colored headings, flags and placeholders), usage errors, `ob routes` (method by color), `ob lint`, `ob init`, `ob generate`, `ob db migrate`/`rollback`, `ob tree`, `ob self list`, `ob sync`, `ob install`, `ob upgrade` and `ob cache clean`. One palette: green worked, yellow warns, red fails, cyan for paths and commands, dim for the secondary.
- **`--color auto|always|never`** on every command. It wins over `NO_COLOR` and `FORCE_COLOR`, and also paints or plains the parser's own output.
- **Examples at the end of `--help`** for `ob`, `init`, `generate`, `resource`, `add`, `doctor`, `routes`, `run`, `test`, `build`, `lint`, `fmt` and `upgrade`.
- **A spinner** on a terminal while `ob install`/`ob upgrade` download. A pipe or a CI log sees none.
- **`--json`** on `ob tree` and `ob self list`.
- On Windows the console is put in ANSI mode at start.
- **`ob completions bash|zsh|fish|powershell`**: a completion script for subcommands (nested too) and flags, generated from the same definition as `--help`.
- `ob config show` colors the TOML (sections, keys, strings, numbers, masked secrets); `ob build` ends with a summary line (what, size, time); `ob queue failed` and the other `ob queue` and `ob db` messages follow the palette.
- `ob test` writes a failed `to_equal` as `expected:` (green) and `received:` (red) with the tables spelled out.
- `ob run <script>` and `ob cmd <name>` suggest the closest name when it is a typo.
- The documentation links the benchmarks from the home page and the menu.
- `ob` runs its commands on a thread with a 32 MiB stack: the 1 MiB stack of the Windows main thread overflowed in `ob init` once the command definition grew.
- Tests: no escape codes in a pipe for 11 commands, `--color` over the environment, `--json` never painted.


## [0.9.24] - 2026-12-19

### Fixed

- **A half-set TLS setting no longer starts the server on plain HTTP.** An incomplete or misspelled `tls` table, a lone `tls_cert`/`tls_key`, or `tls = false` is now an error that names the problem.
- **`ob doctor` checks the certificate.** It fails on an expired certificate or a key that does not match, and warns when it expires in under 14 days; the server warns at startup too.
- **A connection that never finishes the TLS handshake is dropped after 10 s**, and plain HTTP sent to the HTTPS port is named in the log.
- **`router.rate_limit` with an invalid `redis_url` is an error at startup** instead of switching the limit off.

### Added

- Tests: a real TLS handshake (HTTP/1.1 and HTTP/2) with a self-signed certificate, the fail-closed cases, `ob doctor` on an expired certificate, and two processes sharing one Redis limit (runs when `ORBITA_TEST_REDIS_URL` is set).

### Changed

- The operating contract says that the Redis rate-limit store counts in a fixed window.

## [0.9.23] - 2026-12-19

### Added

- **`on_delete` for foreign keys** (`on_delete = "cascade" | "set_null" | "restrict"` on a resource field with `references`, `:on_delete(...)` on a column, `ref=projects:on_delete=cascade` in the generator). It becomes `ON DELETE ...` in the migration, so deleting a project removes its tasks in the database and no table is forgotten in a hand-written cleanup.
- **`router.rate_limit({ methods = { "POST" } })`**: only these methods count, so opening a login page is not an attempt. With `page = true`, a refused browser request (`Accept: text/html`) gets a small page instead of plain text; without it the answer is the plain text it always was.
- **Lint `W009`**: `{{ }}` inside an event attribute (`onclick`, `onsubmit`...), where HTML escaping does not protect JavaScript.
- **Nested membership: `[membership.via]`.** A resource whose rows belong to a row of another resource (a subtask of a task) takes the role from the parent of that row (the project), so the permission check no longer has to be written by hand for each level.
- **A language per request.** `router.locale({ supported, default })` sets `ctx.locale` from `?lang=`, a cookie or `Accept-Language`; templates get `t("text", params?)`; `ctx:validate` writes its messages in that language. A whole sentence is tried as the key before it is read as a path, so the English text can be the key, and `pt-BR` falls back to `pt`.
- **Layouts can read the page's data** as `ctx.page` (`{{ ctx.page.title }}`).
- **Islands redraw by patching.** Only what changed is touched, so focus, selection, scroll and CSS transitions survive a redraw, and `key` keeps list items in place. Before, the whole island was rebuilt on every change, which is why forms and animated parts had to live outside islands.
- **Island lifecycle: `ref`, `onMount`, `onCleanup`.** `ref={box}` gives the element in `box.current`, `onMount(fn)` runs once after the first draw (a function it returns is its cleanup), `onCleanup(fn)` runs when the island is removed, and `mount()` now returns an `unmount()` function. Work that needs the element (measuring, animations in JavaScript, a third-party widget) no longer has to leave the island for a separate `app.js`. A function passed as an argument can span several lines in the JavaScript compiler.

### Changed

- **`ob test` warns when an exported `DATABASE_URL` or `CACHE_DRIVER` overrides `config.test.toml`.**
- **`ob test --coverage` measures route files and leaves the test files out of the totals.** The percentage drops to what the app code really has.
- **Template errors inside an attribute name the attribute and the line.**
- **The generated model of a resource with `expires_in` fills the expiry on `Model:create`**, as the routes already did.

### Fixed

- **`[storage] root` and `[mail]` follow the active profile.** `config.test.toml` now reaches the default disk and the mail settings; a test upload no longer lands in the development folder.
- **A function written on one line compiles in islands.** `local function inc() state.n = state.n + 1 end` left its block open in the generated JavaScript, so the next function nested inside it and the island never ran, with no error from the compiler. One-line functions (including empty ones and `return function() ... end`) now close themselves.
- **`style` as a table in islands.** `style={{ display = "none" }}` was written as `style="[object Object]"`; each property is now set on the element.
- **A conditional inside a tag is an error that says what to do.** `<input @if (on) { checked } />` was copied into the page as loose text and the browser dropped the attribute. It is now a template error pointing to `:checked="cond"`. A page that did this and kept working before now answers `500` until the tag is fixed.
- **A route with only `load` can redirect.** A file route with `load` and no `.html` answered `405` to a `GET` even when `load` returned `ctx:redirect(...)`, so redirect-only routes needed an empty template beside them.
- **`[mail]` placeholders are expanded.** `from = "${MAIL_FROM:noreply@orbita.local}"` reached the log driver and the sender as that literal text, while `ob config show` printed the expanded value.
- **`kill` on `ob run <script>` reaches the script.** A `SIGTERM` (or `SIGHUP`) ended `ob` and left the server the script had started running and holding its port; the signal is now passed on and `ob` waits for the script to end.

## [0.9.22] - 2026-12-19

### Fixed

- **`ob:broadcast` crosses workers** (RT-01). With `workers > 1`, a message published in one worker reached only the clients of that worker, and presence listed only its members (24% to 33% of the messages arrived with four workers). The parent process now relays what the workers publish over a loopback connection protected by a token: every worker delivers it, in the order it was published, presence is shared, a worker that starts later is told who is present, and a worker that dies takes its members off the list. `broadcast.to` still returns the subscribers of its own worker. The docs no longer say to use `workers = 1`.

## [0.9.21] - 2026-12-19

### Added

- **Agent mode and an audit log** (AG-05). `ORBITA_AGENT=1` or `[agent] mode = true` in `ob.toml`: permissions come from `[permissions]` only (the `--allow-*` flags and `allow_all` are refused or ignored, no network unless `net` is listed, writes stay inside the project), and a denial names the key to add. Every `ob` command run in the mode appends one JSON line (time, command without secrets, exit code, duration) to `storage/logs/agent.log`; `ob agent log` (and `--json`) shows them, newest first. Without the mode nothing changes. The page [Agent mode and the audit log](docs/guides/agent-mode.md) says what it does not stop.

### Changed

- **Generate first, edit second** is now a rule with the list of generators and what to do after one runs: in the `AGENTS.md` that `ob init` writes, in the `writing-orbita-apps` skill (a table of "I want X, run Y") and in the generators page. `ob agent skills --update` carries the skill to existing projects; an existing `AGENTS.md` is never rewritten.
- The README and the performance guide link the benchmarks repository, `k-wrk/orbita-bench`, with the numbers of each release.

## [0.9.20] - 2026-12-18

### Changed

- The broadcast and realtime docs now say that, with several workers, channels, subscribers and presence belong to one worker each: a message published in one worker reaches only the clients of that worker.
- `ob:auth` no longer reads the configuration files each time it signs or verifies a token: the secret is resolved once per project directory (a `--watch` restart resolves it again). The HTTP server also shares the request handler behind a reference count instead of cloning the Lua function for every request, and keeps the `Accept` and `Content-Type` headers while it fills the headers table instead of reading them back out of Lua.
- **With several workers, each runs the async runtime on its share of the CPUs** (CPUs divided by workers, at least one thread), where every worker used one thread per CPU. Four workers on four CPUs now use one thread each, which answered plain-text and JSON routes 8% to 10% faster in a four-CPU container, because the threads of a worker only queued on the lock of its Lua state. `TOKIO_WORKER_THREADS` set in the environment still wins. A single worker is unchanged.
- The HTTP server no longer reads the configuration files on every request. Whether the app runs in production is resolved once when the server starts (a `--watch` restart resolves it again). Measured with a profiler, the reads (`getcwd`, `config.toml`, `.env`) took about a third of the time a worker was busy on a plain-text response.
- **The PostgreSQL pool is 16 connections per worker, up from 4**, because a handler that waits on the database no longer holds the worker, and 4 connections became the limit. Total connections are workers × 16: with several workers, check the server's `max_connections` (100 by default) or set `ORBITA_DB_POOL`.
- **The access log is written in batches when stdout is not a terminal** (a pipe, a file, a container's log driver): the server fills a buffer and writes it every 50 ms and when it stops, instead of one write per request. On a terminal each line still appears at once. `ORBITA_ACCESS_LOG_BUFFER=off` goes back to one write per line; a server killed with `SIGKILL` can lose up to 50 ms of lines.
- A gzip response is compressed once per distinct body: static files, cached pages and answers that do not change are no longer compressed again on every request.
- Per-request work on the HTTP path is a little smaller: header values are not copied before Lua takes them, and the query table is sized for its fields.

### Added

- A `mimalloc` cargo feature (off by default) that replaces the allocator: `cargo build --release --features mimalloc`. It stays off until a benchmark shows the gain.
- **Workers are supervised.** With `workers > 1` the parent starts a replacement, with the same `ORBITA_WORKER_ID`, for any worker that exits: pauses that grow while a worker keeps crashing (200 ms, doubling, up to 5 s), no pause for a clean exit, and an id that dies 5 times in 10 s is given up on without taking the cluster down. Stopping asks every worker at once and waits under one deadline (`ORBITA_SHUTDOWN_TIMEOUT`, 8 s) instead of 8 s per worker, without the external `kill` command. A worker stops when its parent is gone. `max_requests` is spread by about ±10% per worker and the parent replaces the worker that reaches it. See `docs/runtime/cluster.md`.
- `ORBITA_HANDLER_TIME_LIMIT=<seconds>` ends a Lua handler that runs that long without awaiting (an endless loop) with a `504`; off by default.
- PostgreSQL: connections keep their prepared statements (up to 256 each); the pool size is set with `?pool=8` in the URL or `ORBITA_DB_POOL` (1 to 64, default 16); `workers = "auto"` (or `ORBITA_WORKERS=auto`) starts one worker per CPU.
- PostgreSQL: in a request handler, `db:exec`, `db:query`, `db:query_one`, the table methods and the query builders let other requests run while the database answers, so one worker keeps many requests in flight. Inside `db:transaction` they still wait as before.
- `db:batch({ { sql, params }, ... })` sends several statements to PostgreSQL in one round trip and answers, in order, the rows of each one that returns rows and the count of changed rows for each that does not. On SQLite and MySQL the statements run one after the other. The PostgreSQL connection thread now drives `tokio-postgres` directly.
- Generated Mongo resources accept `?q=` (free-text search over the text fields, or the fields `[admin] search` names), like the SQL ones. Run `ob resource apply` on an existing Mongo resource to get it.
- `tests/store_conformance.rs`: one scenario (create, list, sort, filter, page, unique, validation, update, delete, unknown ids) that SQLite, PostgreSQL, MySQL and MongoDB must answer the same way; the stores beyond SQLite run when `ORBITA_TEST_PG_URL`, `ORBITA_TEST_MYSQL_URL` and `ORBITA_TEST_MONGO_URL` name a server, as in CI.

### Fixed

- **`ob:broadcast` over a WebSocket delivered nothing.** A client that subscribed got the `subscribed` answer, but no message published afterwards: the task that forwards a broadcast could not `send` on the socket while the handler waited in `recv`, failed with `error borrowing userdata`, and dropped the subscription, so the next publish counted no subscriber. The socket methods no longer keep the socket borrowed while they wait. A test with a real WebSocket client covers it.
- With `max_requests` set, a keep-alive connection that stayed open no longer holds up every other connection of that worker: the server accepts connections as usual, and once the limit is reached it stops accepting and lets the requests in flight finish.
- `cargo install --git https://github.com/k-wrk/Orbita.git` failed ("multiple packages with binaries found") because the repository holds more than one package with a binary. The README, the install pages, `UPGRADE.md`, the production guide and the installer fallbacks now name the package: `cargo install --git https://github.com/k-wrk/Orbita.git orbita-cli`.
- `Model:find(id)` on PostgreSQL returns `nil` for an id that cannot be the key (`/items/abc` on an integer key) instead of raising a query error, so a generated route answers 404 like it does on SQLite and MySQL.
- `ob` ends quietly (status 141, like any Unix tool) when its output goes to a pipe that closes early, as in `ob docs | head`; it used to print a panic message.
- `ob doctor` warns when a local secret file (`.env`, `config.local.toml`, `storage/.app_secret`) is already tracked by git, even if `.gitignore` lists it: ignoring a file does not untrack it.

## [0.9.19] - 2026-12-16

This release also carries the work planned as 0.9.18 (validation, seeds, database commands); there is no 0.9.18.

### Changed (BREAKING)

- **`ob db migrate`, `rollback`, `prepare`, `seed` and `ob resource apply` ask before they change anything.** With a
  terminal on stdin they print the target and what will change and ask; **without a terminal and with `CI` unset
  they refuse unless `--yes` is given** (a script that ran `ob db migrate` outside CI must add `--yes`). With `CI`
  set they run as before. Nothing pending means nothing to ask.
- **`ob db seed` no longer runs a seed that already ran.** The second `ob db seed` does nothing; `--force` runs it
  again. A project that seeded before 0.9.18 has nothing recorded, so its first run after the upgrade seeds once more.
- **`ctx:validate` returns typed values.** A field whose rules include `integer` or `number` comes back as a number,
  and one with `boolean` as a boolean; every other field stays text. A handler that compared a validated value with
  a string, or called `tonumber` on it, must change (see `UPGRADE.md`).

### Changed

- **`ob init` writes `AGENTS.md` by default** in a new project (`--no-agent` opts out). `--agent` is the new name of
  `--agent-init`, which still works and prints a deprecation notice; `ob init --agent` alone in an existing project
  writes only that file. An existing `AGENTS.md` is never overwritten.
- **Terminal output of `ob run`.** The request log has fixed columns (level, id, method, path, status, duration);
  on a terminal the id is shortened to its last 8 characters and a long path is cut, in a pipe or CI both stay whole.
  The JSON log format is unchanged. `[watch]` and "server listening" lines use the same level column
  (` info  server listening on ...`), and on a terminal `ob run` first prints `ob <version> · <env> · <config file>`.

### Added

- **`ob doctor` warns** when a project with `AGENTS.md` or `.agents/` keeps `.env` or `config.local.toml` and no agent ignore file names it (`ob agent ignore` fixes it).
- **`ob agent ignore`** writes `.geminiignore` and `.aiderignore` from one list (never over an existing file) and prints the
  Claude Code `permissions.deny` rules and the GitHub Copilot content-exclusion paths to paste.
- **`ob agent skills [--update] [--yes]`** compares the project's agent skills with the ones this `ob` carries, shows the
  line differences, and replaces them only with `--update` and a yes (your copy is kept as `SKILL.md.bak`). Skills
  now record `orbita-version:`. `ob upgrade` points to it.
- **`ob init --web` writes a `/live` example page** that updates one block without a reload, with a test.
- **A development panel for `ob run dev`** (a terminal UI, like `php artisan dev`): tabs for the server, the queue
  worker (only with `[queue]`) and the file watch, scrollable history, and a clean terminal on exit. `--no-tui` (or
  `ORBITA_NO_TUI=1`, or output that is not a terminal) keeps the plain output. It is the default Cargo feature `tui`
  (`ratatui`); a build with `--no-default-features` has no panel.
- **A fifth agent skill, `building-orbita-ui`**, and updated `writing-orbita-apps`, `writing-orbita-db` and
  `testing-orbita` (uploads, live blocks, assets, icons, realtime tests, the data-protection habits). The generated
  `AGENTS.md` gained working rules: generate before writing by hand, run `ob fmt && ob test && ob lint`, relay what was
  not verified, never push, publish or delete data unasked. `docs/guides/agent-decisions.md` records the nine decisions.
- **`ob run` no longer prints `HTTP connection error: read header from client timeout`** for a connection that sat
  idle (a browser opens one ahead of time). A malformed request or any other protocol error is still reported. A
  client that sent part of a header and stalled is also quiet: the server cannot tell the two apart.
- **`--json` on `ob test`, `ob lint` and `ob db status`**, with one document on stdout (`{ ok, items: [{ name,
  status, message }] }`; `ob test` adds `passed`, `failed`, `skipped`) and an unchanged exit code. Every document
  carries `summary.verified` and `summary.not_verified`, and the text output of `ob test` and `ob lint` ends with the
  same "what was not checked" sentence.
- **Lint rules for sharp edges**: `W005` (`Model:delete(...)` that removes nothing), `W006` (a template loop
  variable named like a global), `W007` (a table key written twice) and `W008` (`form.submit()`). Each is a warning;
  the web scaffold lints clean. `{{{ raw }}}` without the `ob:trusted-html` marker was already `W001`.
- **`ob g icon <name> [--solid]`** copies a Heroicons (MIT) icon into `public/icons/` and adds a CSS class
  (`.icon-<name>`, a mask that takes the text colour) to `public/icons/icons.css`. Idempotent; a missing name lists
  the near matches; the licence text is copied with the first icon and ships with the 360 KB icon table embedded in the binary.
- **Testing realtime.** `broadcast.connect(request?)` is a test client for WebSocket delivery (`subscribe` through
  the real authorizers, `wait`, `received`, `close`) and `broadcast.collect_sse(response, opts)` reads a streaming
  SSE route without a network. `ob test` gives each test file its own copy of the migrated database, so two files
  can create the same table. See the testing guide.
- **`ob:time`**: `format`, `relative`, `parse` and `now` for the UTC text a database returns, with month and day
  names and the "5 min ago" words from the `[time]` table of the locale catalogue (English built in, `pt-BR`
  provided), and a time zone as a fixed offset (`-03:00`). The time-zone database was measured at +1.2 MB on the
  release binary and left out, as agreed.
- **Upload helpers.** `ctx:upload(field, { max_size, types })` returns the file or a problem+json answer (413, 415,
  422), judging the type from the file's bytes rather than its name; `image/*` never includes SVG.
  `storage.inline(bytes)` serves a raster image with `nosniff` and a private cache and refuses everything else.
- **Static files are revalidated outside production** (`Cache-Control: no-cache`, with the `ETag`), not only under
  `--watch`, so an edit to `public/` shows at once; production keeps `immutable` for a hashed `?v=` URL and one hour
  for the rest. `asset("name")` re-hashes a file when its modification time changes (it used to keep the first hash
  in production), and a name with no file prints one warning and links without a hash. The web scaffold links
  `styles.css` through `asset()`, and `ob lint` reports `W004` for a hand-written `?v=`.
- **Partial responses and live blocks.** `?partial=name` (or `ctx:render_partial("name")`) answers with only the
  element marked `data-live="name"`, without the layout; a missing block is a 404. `/_orbita/live.js`, embedded in
  the binary, sends a `data-live-form` with `fetch`, swaps the block, keeps open `<details>` and never submits a
  second time. See the guide *Pages that update*.
- **`--dry-run`** for `ob db migrate`, `rollback` and `prepare`: prints the target and what would change, and reads
  the database without writing to it (a missing SQLite file is not created).
- **A SQLite backup before a migration.** `migrate`, `rollback` and `prepare` copy a SQLite database to
  `storage/backups/<name>-<time>.db` with SQLite's online backup (it keeps rows that are still in the WAL file);
  `--no-backup` skips it. **`ob db backup`** makes one on request; for PostgreSQL and MySQL it says so and points
  to `pg_dump` / `mysqldump`.
- `ob resource apply` prints the migration file it will write before it writes it.
- **Seed history.** `seeds/*.tyl` run in name order and each one is recorded in `_orbita_seeds` with the checksum of
  its file. `ob db seed` skips a seed that already ran and reports one whose file changed; `--only <name>` selects
  one seed and `--force` runs it again. `ob db status` lists the seeds beside the migrations and `ob doctor` warns
  about a changed one. A project with only `seeds/seed.tyl` has one seed named `seed` and is unchanged;
  `ob db seed <path>` runs one script and records nothing.
- **More validation rules:** `min_value` and `max_value` (compare the number), `boolean`, `url`, `uuid`, `date`,
  `datetime`, `slug`, `phone`, `pattern` (the `regex` crate, no backtracking), `same:other`, `after:other` and
  `required_if:other,value`. Every rule has an English and a `pt-BR` message.
- **`ctx:validate` returns a third value, `codes`:** the name of the rule that failed, per field. The generated
  routes put it in the `422` problem document next to `errors`.
- **Per-field messages:** `ctx:validate(rules, { field = { rule = "text" } })`, or `validation.fields.<field>.<rule>`
  in the locale file.
- **`resources/<name>.toml`:** `min_value`, `max_value`, `pattern`, `example`, `same`, `after`, `required_if`,
  `messages`, and the formats `url`, `uuid`, `date`, `datetime`, `slug`, `phone`. A rule that does not fit the
  field type is refused with the reason before any file is written.
- A [Validation guide](docs/guides/validation.md) and a `[validation]` section in the frozen surface.
- **`http.fetch(url, { allow_private = true })`** reaches a loopback or private-network service (a sidecar, a local
  API) on purpose. The `--allow-net` host list still applies, only `http`/`https` are accepted, and redirects are
  not followed for that call. The default is unchanged: such destinations are refused.

## [0.9.17] - 2026-12-16

### Changed (BREAKING)

- **`ob_sha256$` password hashes no longer verify.** `crypto.verify_password` returns `false` and prints one line.
- **The deprecated names are removed and raise an error naming the replacement:** `router.rate_limit` `window_secs`
  (use `window`), `jwt_sign` `expires_in` (use `ttl`) and the `loader` export of a route file (use `load`). The
  deprecation registry is empty; the framework stays for later use.
- **ACME challenge serving is removed:** `[server] acme_domain`, `acme_email` and `acme_cache_dir`, and the
  `/.well-known/acme-challenge/` route. Certificates are issued and renewed outside Orbita.
- **`Model:delete(id)` is an error** (it built a query that never ran); use `destroy(id)`.

### Added

- **The surface and `UPGRADE.md` change together.** `tests/upgrade_contract.rs` fails when
  `tests/snapshots/surface.txt` changes and the checksum line in `UPGRADE.md` does not, and when a minor
  version from 0.5 has no section. `UPGRADE.md` now has a 0.5.0 section.

### Changed

- The frozen surface has a `[problem]` section (the keys of a problem+json document) and skips names that start
  with `_`; the standard library overview marks each module stable or experimental.
- `query:where_in` is listed in the frozen surface (it was missing from the hand-written `[userdata]` section).
- Orbita is not published on crates.io: the `cargo-binstall` metadata was removed from `Cargo.toml` and the
  README, the install page and `UPGRADE.md` recommend `cargo install --git`.
- The compare links at the bottom of this file cover 0.9.8 to 0.9.17. There is no 0.9.15: its audit shipped as 0.9.17.

### Fixed

- **Templates no longer glue valueless attributes together.** `<input required autofocus />` was sent to the
  browser as `requiredautofocus`, and `required aria-label="x"` as `requiredaria-label="x"`, so the browser
  lost both attributes. The space after a valueless attribute is now kept.

## [0.9.16] - 2026-12-13

### Added

- **Distribution metadata & package manager manifests.** Renamed the Cargo package to `orbita-cli` (keeping library crate `orbita` and binary `ob`) with crates.io metadata and package `exclude` rules; extended `[package.metadata.binstall]` in `Cargo.toml` for `x86_64-unknown-linux-musl` and `aarch64-pc-windows-msvc`, and added `.github/scripts/generate_manifests.py` to generate Homebrew (`orbita.rb`), Scoop (`orbita.json`), and Winget (`k-wrk.Orbita.yaml`) manifests from `SHA256SUMS`.

## [0.9.14] - 2026-12-13

### Added

- **Shared Redis rate limiting (`router.rate_limit`).** Supports `store = "redis"`, `redis_url`, `prefix`, and explicit failure mode `on_error = "allow" | "deny"` using an atomic Redis `INCR` + `EXPIRE` script.
- **Native TLS and ACME HTTP-01 helper.** `[server]` accepts `tls_cert`, `tls_key`, `acme_domain`, `acme_email`, and `acme_cache_dir`; `http.serve({ tls = { cert, key } }, handler)` serves HTTPS with HTTP/1.1 & HTTP/2 ALPN; `ob doctor` validates PEM certificate and key files.
- **Windows ARM64 & Linux x64 musl release targets.** Added `aarch64-pc-windows-msvc` (`ob-windows-arm64.zip`) and `x86_64-unknown-linux-musl` (`ob-linux-x64-musl.tar.gz`) to `.github/workflows/release.yml`, `ob install`, `install.sh`, and `docs/install.sh`.
- **Optional Cargo features per backend.** Added `postgres`, `mysql`, `mongo`, `redis`, `sqs`, and `rabbitmq` Cargo features (all enabled by default) so source builds can omit unused drivers with `--no-default-features --features ...`; disabled backends report clear runtime errors naming the required feature.

## [0.9.13] - 2026-12-13

### Added

- **`install.ps1`**: `irm https://k-wrk.github.io/Orbita/install.ps1 | iex` installs Orbita on Windows
  (checksum verified, `ob.exe` in `%USERPROFILE%\.orbita\bin`, user `PATH` updated). CI runs it on
  `windows-latest` against the latest release.
- **`ob upgrade [--to V] [--check] [--yes]`** moves a project to a newer Orbita: it lists every BREAKING
  entry between the locked (or running) version and the target, read from the GitHub release notes, then
  installs the target, rewrites `[project] orbita` and records the version in `ob.lock`. `--check` only
  reports. The release list comes from `ORBITA_RELEASES_API` when set (a mirror).
- **`ob self prune [--dry-run] [--keep N] [--yes]`** removes installed Orbita versions that nothing needs:
  it keeps the running one, the newest, the ones locked in `ob.lock` or picked by the pin of every project
  where a pinned command has run (listed in `~/.orbita/projects`). It asks before deleting.
- **The Orbita version in `ob.lock`.** `ob sync` records `[orbita] version` the first time, `ob self lock`
  records the running version on purpose, `ob install` with no version installs the locked one (else the
  lowest the pin accepts), `ob doctor` warns when the running `ob` is not the locked version, and
  `ob self list` shows it. A project with no `[project] orbita` pin is not locked. The lock keeps no hash
  (an archive differs per platform); the download is still checked against `SHA256SUMS`.

## [0.9.12] - 2026-12-13

### Added

- **`ob:admin` graduated from experimental.**
  - Store-agnostic data-source interface (`admin.sources.from_sql`, `from_mongo`, `from_memory`, `wrap`) supporting `ob:db`, `ob:mongo`, and custom sources.
  - Automatic per-model configuration from `resources/<name>.toml` (`list`, `search`, `filters`, `order`, `per_page`, `hidden`, `readonly`, `one_of`, `references`).
  - Offline embedded stylesheet served at `<base>/assets/admin.css` with `Cache-Control` and `ETag`/`304 Not Modified`, zero inline `<style>`, and themes (`silk`, `sunset`, `auto`) plus `--orb-accent` via `[admin]` in `config.toml`.
  - Foreign-key (`ref=`) `<select>` dropdowns and list labels when the referenced model is mounted.
  - Built-in `/admin/queue` page (behind `guard` with CSRF) when `[queue]` is configured, supporting pause/resume/retry/discard.

## [0.9.11] - 2026-12-13

### Added

- **`[membership]` in a resource** (`parent`, `table`, `roles = { read, write, delete }`): rows that belong
  to a project or team. The role a user holds in the join table decides what the generated routes allow:
  no role is a `404`, a role that does not cover the action a `403`, the list shows only the user's parents.
  `ob:db` queries gain **`:where_in(column, list)`**.
- **`expires_in` on a resource `datetime` field** (`"30m"`, `"1h"`, `"7d"`): the value defaults to now plus that
  long, and the model gets `expired()` and `prune_expired()`. **`ob db prune [--dry-run]`** deletes the expired
  rows of every resource that has one.

### Changed

- **The web scaffold builds its app in `src/app.tyl`.** `ob init --web` writes `create_app()` in
  `src/app.tyl` (as `--api` already did) and a `src/main.tyl` that only serves it, so a test can create the
  app without binding a port; the scaffold's own test now does, and also checks the security headers.
  Existing projects are not touched.
- **`ob g resource` registers a new resource's routes in `src/app.tyl`**, before `return app` of
  `create_app`, when the app lives there; a project that builds the app in `src/main.tyl` keeps working
  as before. Running it twice never adds the line twice.

## [0.9.10] - 2026-12-13

### Added

- **`ob test` automatic migrations (`--no-migrate`).** When `migrations/` contains `.sql` files, `ob test` applies them once before the first test file (backing `:memory:` runs with an ephemeral temporary SQLite file cleaned up on exit). Pass `--no-migrate` to opt out.
- **Async page routes, layouts, and error pages.** File-based route functions (`load`, `action`, HTTP method exports, `_layout`, `_error`, `_404`) and `app:handle` / `app:test_request` now execute asynchronously via `call_async`, allowing `mail.send`, `http.fetch`, disk I/O, and remote queue pushes inside page routes.
- **Streaming Server-Sent Events (`ctx:sse`).** `ctx:sse(function(emit) ... end, { keep_alive = 15 })` streams events over a live HTTP response body, sends periodic keep-alive comments, sets `Cache-Control: no-store`, and cancels the producer immediately when the client disconnects.
- **Derived network permissions.** When `[permissions].net` is omitted in `ob.toml`, Orbita derives the minimal network allowlist from `config.toml` (`[server]`, `[database]`, `[cache]`, `[queue]`, `[mail]`) and `ob doctor` prints the derived hosts. Explicit `net = [...]` (including `net = []`) always wins.
- **`ob test --watch` (`-w`).** Re-runs tests automatically when source or test files change and exits cleanly on Ctrl+C.
- **`ob test --coverage` and `--lcov <file>`.** Reports per-file statement line coverage using Luau's native coverage API (`mlua` `coverage_level = 1`) with zero overhead when disabled.

## [0.9.9] - 2026-12-13

*Milestone 0.9.9, "Security & reliability hardening".*

### Security

- **Network sandbox (`permissions.check_net`).** Host extraction now splits the URL authority before stripping `userinfo@` (closing the `https://evil.com/@allowed.com` bypass), pins `host:port` entries without matching subdomains, fails closed on an empty `--allow-net=""` flag, and is enforced by the `redis`, `rabbitmq`, and `sqs` queue drivers.
- **MongoDB (`ob:mongo`).** `coll:find_by()` now runs `validate_filter()`; filter validation recurses into `$and`/`$or`/`$nor` subfilters and field predicates; `validate_field` rejects leading `$`; `limit(0)` returns an empty list instead of disabling the cap.
- **HTTP server & middlewares.** Transport-layer 500 errors in `http.serve` mask internal details in production; `/__orbita/live` and `/__orbita/client.js` are disabled in production; HTTP/2 enforces `max_concurrent_streams(100)`; `http.fetch` resolves DNS and enforces `http`/`https` on redirect targets; `router.cors({ origins = {} })` fails closed and appends to `Vary`; `ctx:redirect()` requires a host delimiter for same-origin URLs; `ctx:set_cookie()` / `ctx:clear_cookie()` sanitize `path` and `same_site`; `router.rate_limit({ trust_proxy = true })` reads the rightmost `X-Forwarded-For` entry; static file serving canonicalizes against the mounted directory rather than the project root.
- **Resources & Admin.** Generated resource routes exclude `hidden` and `readonly` fields from `POST`/`PUT` input and reject `hidden` fields in `admin.search`; `Resource::check` rejects Lua keywords and newlines in `path`. `ob:admin` hides sensitive columns (`password_hash`, `secret`, `api_key`, …) by default, supports `opts.hidden` / `opts.readonly`, and removes inline `onsubmit` handlers for strict CSP.
- **Mail, Database, Storage & Auth scaffold.** `ob:mail` confines email templates to the project directory and applies 30s timeouts to SMTP and Resend; PostgreSQL `SslMode::from_url` no longer scans credentials when a URL has no query string; MySQL DDL string defaults escape backslashes; `s3` and `sqs` plaintext `http://` checks are case-insensitive and `sqs` parses localhost endpoints with `Url::parse`; `ob g auth` strips `password_hash` from `ctx.user`, caps password length at 128 chars, and triggers `crypto.needs_rehash`.
- **TLS for Redis & MySQL.** Enabled `rustls` TLS support for `redis` (`rediss://`) and `mysql`.
- **Toolchain & Installers.** `ob install` enforces HTTPS-only redirects, exact version token matching, and bounded zip decompression (defeating zip bombs); `install.sh` and `site/install.sh` fix architecture tags (`x64`/`arm64`), SHA-256 verification, and enforce `--proto '=https' --tlsv1.2`.

### Fixed

- **MongoDB `update_one` / `delete_one`** now execute `update_one` / `delete_one` instead of `update_many` / `delete_many`.
- **Broadcast WebSocket deadlock.** Split `WsSocket` into independent read/write halves so concurrent `broadcast` sends are no longer blocked by `recv()`, release the authorizer lock before calling Lua, handle `RecvError::Lagged`, and cap subscriptions per socket.
- **Tailwind standalone cache.** Fixed temporary file collision (`tailwindcss.tmp`) that overwrote the downloaded binary with its SHA-256 text on all platforms, and made cache-hit verification fail closed if `.sha256` is missing.
- **CSRF middleware panic.** Eliminated UTF-8 byte-slice panics on non-ASCII `Authorization` headers and skipped body parsing when `X-CSRF-Token` is already present.
- **HTTP/2 `Cookie` header.** Multiple `cookie` header frames are now joined with `"; "` instead of overwriting earlier cookies.
- **Package fetcher symlinks.** Preserved validated relative symlink targets instead of writing absolute staging paths.
- **Nested `ob` dispatch.** `OB_DISPATCHED` now only aborts when dispatching to the same version, allowing scripts to invoke `ob` in sub-projects pinned to another version.
- **Queue & Postgres edge cases.** RabbitMQ `flush()` now purges all failed queues and `redact()` is case-insensitive; batch counters handle jobs with empty IDs; `pg_numeric` guards against negative `ndigits` and handles `Infinity`/`-Infinity`.

## [0.9.8] - 2026-12-13

*Milestone 0.9.8, "One version per project".*

### Added

- **One Orbita version per project.** `[project] orbita = "^0.9.8"` in `ob.toml` says which Orbita the
  project needs (Cargo's requirement syntax). Every `ob` command reads it: if the running version
  satisfies it, the command runs; if not, `ob` hands the command, with the same arguments and exit code,
  to the highest installed version that does (`~/.orbita/versions/<version>/ob`, or `$ORBITA_HOME`); if
  none is installed it stops and prints `ob install <version>`. `ob init` writes the pin. A project with no
  `[project]` section behaves as before.
- **`ob install [version] [--yes]`** downloads that version from the GitHub release (or the mirror in
  `ORBITA_RELEASE_URL`), checks it against the release's `SHA256SUMS`, runs it once to confirm its version
  and installs it next to the others. It is the only command that downloads, it asks first, and without a
  terminal it needs `--yes`. With no version it installs the lowest one the pin accepts. **`ob self
  list`** shows the installed versions, the running one and the pin.
- `ob doctor` checks the pin against the running version (a failed check, not a refusal to start).
- A script in `[scripts]` runs with the `ob` that started it first in `PATH`, and `OB_BIN` holds its path,
  so `ob run dev` never starts a different version of itself.

- **Resources: relations, "last modified", sorting, scope.** A field takes `ref=<table>` (`references =
  "<table>"` in the file): a real `FOREIGN KEY` with an index, `:references()` in the model and a `422`
  for a missing parent. `timestamps = true` (on for new resources) adds `updated_at`, refreshed by every
  update. `GET` on the list takes `sort=-field,field`, `field=value` filters and `q=` search. `scope =
  "owner_id"` limits every endpoint to the rows of `ctx.user`. The shorthand takes `in=a,b,c` and
  `default=x`. `ob g resource` registers the routes in `src/main.tyl`, and `ob resource apply` writes a
  starter file you deleted. `ob init --web` ships a passing test for the home page.

- A resource can have `actions = []`: only the model and the migration are generated (no routes, no test), and the routes are yours.

### Changed

- On a terminal, every `ob` command (help, version and usage errors included) prints one blank line
  before its output and one after it, so the prompt never touches the text. Piped output, `--json` and
  `ob lsp` are unchanged. `ob tasks`, `ob test`, `ob search` and `ob cmd` no longer add blank lines of
  their own at the edges.
- **BREAKING (behaviour).** The `[cache]` section of `config.toml` (and `CACHE_DRIVER`, `REDIS_URL`) is
  applied when the app starts. It was parsed and then ignored, so the cache stayed in memory unless the
  code called `cache.use(...)`. An app that set `driver = "sqlite"` or `"redis"` there now really uses it
  (and a wrong value is an error). `ob init --web` now defaults to `sqlite`, so the sessions of
  `ob g auth` survive a restart.

### Fixed

- `ob run --watch` did not stop on Ctrl+C when a server was running: the watch loop kept the process
  alive after the server had shut down, leaving it (and its port) behind once the terminal closed.
  Ctrl+C now ends the watch after the server finishes its open requests (at most seven seconds; a
  second Ctrl+C stops at once). `ob run <script>` stays until its script has finished instead of
  returning the prompt early, and reports `128 + signal` when the script was killed by one.
- The documentation told you to install packages with `ob install`; the command is `ob sync`.
- A handler that waits (the disk of `ob:storage`, the network, `cron.sleep`) failed with `attempt to
  yield across metamethod/C-call boundary` behind `router.csrf()`, `rate_limit`, `security_headers`,
  `cors`, `metrics` or `require_signed`: those middlewares called `next()` from a plain function. They
  are asynchronous now.
- The `req` an `ob:broadcast` authorizer (and a WebSocket handler) receives now has `headers` and
  `cookies`; it had only the path and the query string, so a channel could not be authorized by the
  session cookie.
- `router.csrf()` did not read `_csrf` from a `multipart/form-data` body, so every upload form was a 403.
- The web scaffold wrote `<html lang="pt-BR">` while its config says `en`; it is `en` now.

## [0.9.7] - 2026-12-12

*Milestone 0.9.7, "Resources".*

### Added

- **Resources.** `resources/<name>.toml` describes a thing in your app: typed fields (`required`,
  `unique`, `default`, `min_length`, `max_length`, `one_of`, `format = "email"`, `hidden`, `label`,
  `readonly`), the actions to expose, a URL path, a page size and an `[admin]` section (`list`, `search`,
  `filters`, `order`, `per_page`). `ob g resource <name> field:type ...` writes the file and applies it.
- **`ob resource diff` and `ob resource apply`** compare the file with the copy of the last apply
  (`resources/.applied/<name>.toml`), show what would change, rewrite the generated files and write the
  migration for what is safe on a table that has rows. A new `NOT NULL`-without-default or `UNIQUE`
  column, a removed field and a changed type are reported as notes for a hand-written migration.
- **Two stores.** `store = "sql"` (`ob:db`, with a migration) or `store = "mongo"` (`ob:mongo`, no
  migration, a unique index for each `unique` field). The CRUD routes behave the same on both: a page
  with `total`, `404` and `422` problem documents, `409` on a duplicate, hidden fields never returned.
- **A clear line between generated and yours.** `*.generated.tyl` files are rewritten on every apply;
  `model.tyl`, `routes.tyl` and the test are written once and never touched again.
- An optional text field of a resource is cleared by sending an empty string in the update body
  (`ctx:validate` skips empty values, so the generated route handles it); `ob resource apply` writes a
  generated file again whenever it differs from what `ob` generates now, not only when the resource
  file changed.
- **Colors for the command line.** Errors, `ob test`, `ob doctor`, `ob tasks`, `ob queue`, `ob db` and
  `ob resource` use one color helper (`orbita::style`) that paints only on a terminal and honours
  `NO_COLOR`, `CLICOLOR_FORCE`, `FORCE_COLOR`, `CLICOLOR=0` and `TERM=dumb`. Until now the error report
  painted even when piped and ignored `NO_COLOR`.
- **`ob tasks`** lists the `[scripts]` of `ob.toml` with the command each one runs (`--json` for tools).
- `CollectedColumn::from_model_column`, so the generator asks the same questions as `ob db migrate --generate`.

### Changed (BREAKING for scripts that read the console access line)

- **Request ids are ULIDs and the access log has colors.** Generated ids were 32 hex characters; they are
  now ULIDs (26 characters, a millisecond timestamp first, so they sort in the order requests arrived,
  still unique across processes and cheap to make). A client's own `X-Request-Id` is kept as before. The
  console line is `[info] [ULID] GET    /items 200 3.4ms` instead of `[info] GET /items 200 3.4ms
  request_id=...`, with the id dimmed, the method in cyan, the status by class (2xx green, 3xx cyan, 4xx
  yellow, 5xx red) and a request over 500ms in yellow. Piped or with `NO_COLOR` it is the same line
  without escape codes. **Anything that parsed the old `request_id=` of the console line must read the
  bracket instead**; the JSON line, the `X-Request-Id` header and the problem documents are unchanged.

### Fixed

- The access log no longer prints the live reload poll: `ob run --watch` pages ask `/__orbita/live`
  every 400ms and the filter only knew `/_orbita/` (the probes), so the console filled with
  `GET /__orbita/live 200`. Both prefixes are left out.
- The live reload client does not poll while its tab is hidden; it checks once when the tab comes back.
- A thrown table is readable: `error({ code = "E_PAY", message = "card expired" })` printed
  `table: 0x...` and now prints `card expired (code="E_PAY")`. The table `pcall` returns is still the same
  table (it only gains a `__tostring`, and only when it had no metatable).
- A syntax error in a module loaded with `require` named the file that required it; it names the module
  and shows the broken line. An error at the end of a file shows the last line. The unnamed frame of a
  file's top level, which showed as `function ' in '`, reads `in main chunk`.
- PostgreSQL TLS uses the `aws-lc-rs` provider: `rustls::crypto::ring::default_provider` is deprecated
  since rustls 0.23.48 and warned on every `cargo install`.
- `Cargo.lock` no longer pins `serde` 1.0.229 and `pin-project-lite` 0.2.18, which were yanked
  (`cargo install --locked` warned about them).
- The queue's lock and counter upsert on PostgreSQL (`SET n = n + 1` was ambiguous when the row existed),
  which broke `rate_limit` and batch counters there.
- The SQS driver lists, retries and flushes the failed jobs of every queue in use, not only `default`
  (found by running `ob queue check-driver` against ElasticMQ).
- Permissions: a path that does not exist yet is compared with a folder that does, on Windows too.
- Tests and CI on Windows: LF checkouts (`.gitattributes`), TOML literal paths and `\` separators.

## [0.9.6] - 2026-12-12

*Milestone 0.9.6, "Queues".*

### Changed (BREAKING for jobs already waiting)

- **The queue lives in new tables**, `_orbita_queue_jobs`, `_orbita_queue_state` and
  `_orbita_queue_locks`, in the application's database (SQLite, PostgreSQL or MySQL) instead of the
  SQLite-only `_orbita_jobs`. The 0.9.5 API (`queue.open`, `q:push`, `q:process_once`, `q:stats`) is
  unchanged and now runs on them. **Jobs still waiting in `_orbita_jobs` are not seen**: run them
  before you upgrade.
- A dispatch inside `db:transaction` waits for the commit: with the `database` driver the job is part
  of the transaction, with the others it is sent after the commit and dropped on rollback.
- `/_orbita/ready` checks the queue backend again, and `ob db migrate --generate` ignores every
  `_orbita_*` table.

### Added

- **`ob worker`**: loads the job definitions (`src/worker.tyl`) and runs jobs with `--queue` priority
  order, `--concurrency`, `--max-jobs`, `--max-time`, `--stop-when-empty`, per-job timeouts, and a
  graceful stop on SIGTERM/SIGINT (`--grace`).
- **`queue.define` / `queue.dispatch`**: `tries`, `backoff` lists, `timeout`, `delay`, `queue`,
  results kept for `queue.status`, request id carried from the request to the job.
- **Batches**: `queue.batch(jobs, { on_success, on_failure, on_finish, allow_failures })`,
  `queue.batch_status(id)` and `queue.cancel_batch(id)`; callbacks run once, a delivery repeated by
  the broker is counted once.
- **Unique jobs** (`unique_key`, `unique_for`), **chains** (`queue.chain` with `on_failure`), **job
  middleware** (`without_overlapping`, `rate_limit`, `queue.release`), **schedules**
  (`queue.schedule` with `every` / `daily_at`, claimed once per tick across all workers).
- **Operating the queue**: `queue.stats/status/failed/retry/forget/flush/prune/pause/resume` and
  `ob queue stats | failed | retry | forget | flush | prune | pause | resume`, retention
  (`[queue] keep_done`, `keep_failed`), and `orbita_queue_*` metrics.
- **Drivers**: `database` (default), `redis` (Streams, Redis ≥ 6.2), `sqs` (SigV4 over SQS's JSON
  protocol, no AWS SDK; delays up to 15 minutes), `rabbitmq` (quorum queues, TTL wait queues, new
  dependency `lapin`), `sync`; and **custom drivers in Lua** with `queue.register_driver` and
  `[queue] driver_module`. `ob queue check-driver` runs the contract against any of them.
- **Testing**: `queue.fake()`, `assert_pushed`, `assert_not_pushed`, `assert_nothing_pushed`, `pushed`.
- An `ob doctor` queue check, `ob init` scaffolds (`src/jobs.tyl`,
  `src/worker.tyl`, `just worker`), and two guides: *Background jobs in production* and *Writing a
  queue driver*.

## [0.9.5] - 2026-12-12

*Milestone 0.9.5, "Trust".*

### Added

- **Access log.** `http.serve` writes one line per finished request with the method, path (no query
  string), status, duration and `request_id`: JSON in production and with `LOG_FORMAT=json`,
  `[info] GET /items 200 3.4ms request_id=...` otherwise. Probes under `/_orbita/` are skipped and
  `ORBITA_ACCESS_LOG=off` turns it off.
- **CI runs the tests on macOS and Windows** (`portable` job), next to the Linux job with the
  database services.
- **The 1.0 compatibility promise** in the README: what semantic versioning covers
  (`tests/snapshots/surface.txt`), and the deprecation rule.
- **`UPGRADE.md` is public**, with the steps for every release since 0.6.
- **`cargo binstall` metadata** (`[package.metadata.binstall]`) pointing at the release archives. It
  takes effect once the crate is published (LB-09).

### Fixed

- **`ob g app` told you to mount the app in `src/server.tyl`**, a file the scaffolds do not have.
  It names the entry file the project actually has (`src/main.tyl`).
- **Two Portuguese texts in generated code**: the sample page of `ob g app` ("Primeiro item de ...")
  and the web scaffold's home page. The language check now also looks for them.
- The PostgreSQL "TLS connection failed, retrying without TLS" warning printed once per pooled
  connection; it prints once per process and says how to silence it (`sslmode=disable`).
- `SHA256SUMS` mixed upper and lower case hashes; they are lower case now.
- **Guides checked by running them** on a clean project (SQLite, and PostgreSQL 16 for the REST API
  tutorial). Corrections:
  - the tutorials' SQL migrations are SQLite's (`AUTOINCREMENT`); the PostgreSQL and MySQL
    equivalents are stated;
  - `Posts:create` returns the record, not an id, so `Posts:find(id)` in the mini-blog tutorial
    returned `nil`;
  - the fluent query examples used `:select("a", "b")`, `:join(table, "a = b")` and
    `:where("x = ?", 1)`, which are not the API (`:select({ ... })`, `:join(table, left, right)`,
    `:where(col, op, value)`); the same cheat sheet is embedded in `ob docs`;
  - migrations are numbered (`001_...`), not timestamped, and need their `-- +migrate Down` section to
    be rolled back;
  - a generated placeholder page that still calls `model.items()` answers 500 after you replace the
    model.

## [0.9.4] - 2026-12-12

*Column types on PostgreSQL and MySQL.*

### Fixed

- **PostgreSQL: `DATE`, `TIMESTAMP`, `TIMESTAMPTZ`, `TIME`, `NUMERIC`, `JSON`, `JSONB` and `UUID`
  columns were read as `nil`** (the driver returns them in binary form and only text was decoded).
  They now reach Lua as text (`"2026-12-12 15:16:27"`, `"19.90"`, the JSON text). Writing works from
  text too: the server parses `"2026-12-12"` as a date and `"19.90"` as a numeric, so a form value
  can be stored in any column type. `BYTEA` accepts a Lua string.
- **MySQL: `DATE`, `DATETIME`, `TIMESTAMP` and `TIME` columns came back as the text
  `Date(2026, 12, ...)`** (a debug dump). They now read as `"2026-12-12"` and `"2026-12-12 15:16:27"`.

### Documentation

- `docs/stdlib/db.md` explains the portable column mapping (booleans are `INTEGER`, dates `TEXT`,
  by design) and lists how every database type reaches Lua and is written. CI checks the types on
  real PostgreSQL and MySQL.

## [0.9.3] - 2026-12-12

*Milestone 0.9.3, "Distribution & tooling".*

### Added

- **`ob test --filter <text>`** runs only the tests whose name contains the text (case-insensitive),
  or every test of a file whose path contains it. A filter that matches nothing exits with status 1.
- **CI:** the declared MSRV is built on every push (`msrv` job), the documentation examples run
  (`cargo test --doc`), and the dependency lock file is enforced (`--locked`).
- **Releases:** Linux ARM64 binaries (`ob-linux-arm64.tar.gz`) and one `SHA256SUMS` file attached to
  each release, next to the per-archive `.sha256` files. The Intel macOS build moved to the
  `macos-15-intel` runner, since `macos-13` is retired.

## [0.9.2] - 2026-12-12

*Milestone 0.9.2, "Operability".*

### Fixed

- **PostgreSQL: values are converted to the column's type.** The same app that ran on SQLite
  answered `500` on PostgreSQL as soon as a form or `ctx:validate` value (always text) reached a
  numeric column: the `--api` scaffold's `POST /api/v1/items` failed with "error serializing
  parameter". The statement is now prepared, the type of each parameter is read from the server, and
  the value is converted to it (text to number, integer to float, `true`/`false`/`0`/`1` to boolean,
  a typed `NULL`). A value that cannot be converted fails with a message naming the parameter
  (`parameter $2 is a float8 column, and the text 'abc' cannot be used as one`). Found by running the
  scaffold's tests on a real PostgreSQL 16.
- **MySQL: `default_now()` creates a valid column.** The DDL used `DEFAULT CURRENT_TIMESTAMP` on a
  `TEXT` column, which MySQL rejects ("Invalid default value"), so `conn:create_tables` and every
  `ob g model` migration with a timestamp failed. MySQL now gets `DEFAULT (UTC_TIMESTAMP())`.
- **PostgreSQL errors say why.** The driver reported every server error as "db error"; the message
  and SQLSTATE are now shown (`syntax error at or near "AUTOINCREMENT" (SQLSTATE 42601)`), in queries
  and in `ob db migrate` / `rollback`.
- Leftover Portuguese found by a wider check in `tests/language.rs`: the failure messages of the
  built-in `expect` matchers (`esperava ... recebeu`), some LuaX parse errors, `ob run`'s empty
  script list and the "no items" text of the `ob g app` template.
- **`SIGTERM` now drains in-flight requests.** The server only listened for `SIGINT` (Ctrl+C), so
  the stop signal that systemd, Docker and Kubernetes send killed the process at once and cut off
  the requests being served, although the deployment guides promised a graceful shutdown. It now
  stops accepting connections and finishes what is running (up to 5 s) on `SIGTERM` as well. With
  `workers`, the parent forwards `SIGTERM` to each worker and waits for them instead of killing them.

### Added

- **Request ids.** Every request gets an id: a valid `X-Request-Id` from the client or the proxy
  (1 to 128 characters of letters, digits and `-_.:/+=~`), otherwise a generated one. It is
  `ctx.request_id`, the `X-Request-Id` response header, the `request_id` member of every
  `problem+json` document (including `ctx:problem` and the framework's own errors), and a field
  of every `ob:log` line written while the request runs (`context.request_id`). A well-formed W3C
  `traceparent` header is logged the same way as `context.trace_id`.
- **`docs/guides/operating-contract.md`**: what is per instance (TLS, rate limiting, in-memory
  cache, realtime channels, metrics, cron, the job queue), what is shared, the limits that are built
  in, request ids, and a checklist for running more than one instance.
- **Migration lock.** `ob db migrate`, `rollback`, `prepare` and `ob test --reset` take a lock
  before they read which migrations are applied, so two instances that start together (a rolling
  deploy, a scaled-out release job) apply each migration once: the second waits, then finds the work
  done. PostgreSQL uses an advisory lock, MySQL `GET_LOCK`, SQLite an exclusive lock on
  `<database>.migrate.lock` next to the database file (scaffolds ignore it in `.gitignore`). The wait
  is bounded by `ORBITA_MIGRATION_LOCK_TIMEOUT` seconds (120 by default) and prints one line while it
  waits. A crashed instance never holds it: the server drops the lock with the connection and the
  operating system drops the file lock with the process.

## [0.9.1] - 2026-12-12

*Milestone 0.9.1, "English & safe defaults".*

### Changed

- **BREAKING (production only): `ob:auth` checks the signing secret when it loads.** In production,
  an app that loads `ob:auth` now refuses to start unless `APP_SECRET` (or `[app].secret`) is set and
  has at least 32 characters; the error says how to generate one. Before, the problem appeared at
  the first token or session signed. Apps that do not load `ob:auth` need no secret, `ob routes` is
  exempt, and development still generates `storage/.app_secret`. A secret passed explicitly in code
  keeps working. Migration: `export APP_SECRET=$(openssl rand -hex 32)`.
- `ob doctor` applies the same rule: `production secret` fails only when a source loads `ob:auth`,
  and reports "not applicable" otherwise.

- **BREAKING (message text): validation errors are English by default.** `ctx:validate` used to
  return seven fixed Portuguese messages and ignored `[app] locale`. It now returns English
  (`The name field is required.`) and reads `validation.<rule>` from `locales/<locale>.toml`, with
  the English text built into the binary for any missing key. Migration to keep the old text,
  byte for byte: `ob g locale pt-BR`, then `locale = "pt-BR"` under `[app]`. Code that compared the
  message text must change; the keys of the errors table (the field names) are unchanged.
- **Orbita speaks English.** The error and status messages of the runtime and the CLI (bundler,
  dependency sync, generators, JSX/LuaX errors, the built-in test assertions, the `ob run` script
  list, the SQLite module) and the 404 page of the web scaffold were Portuguese and are English now.
  Programs that matched those texts must be updated. The comments and doc comments in `src/` are
  English too, and `tests/language.rs` fails the build on accented text or Portuguese words in
  comments (UTF-8 fixtures in test code and the `pt-BR` catalogue are exempt).
- `ob:i18n` starts in the locale configured in `[app] locale` instead of always `en`.

- **`ob test` runs under the `test` environment** when `APP_ENV` is not set, so `config.test.toml`
  applies without remembering a flag. It outranks `[app].env` of the files (usually
  `${APP_ENV:development}`); an explicit `APP_ENV` or `ORBITA_ENV` still wins. `ob init --api` and
  `--web` now write a `config.test.toml` with an in-memory database, so the scaffold's tests no
  longer write to `storage/app.db`. Projects that use a database but have no `config.test.toml` get
  one warning naming the database the tests will use. Existing projects: add the file.
- **BREAKING (flag): `ob test --reset` only accepts a database whose name contains `test`**
  (`orbita_test`, `suite_test.db`, `:memory:`). `storage/app.db` or `postgres://.../orbita` are
  refused before anything is touched, because `--reset` drops every table.

### Added

- **`ob g locale <language>`** publishes a message catalogue into `locales/<language>.toml` and
  never overwrites. `en` and `pt-BR` ship translated; any other language starts from the English
  text with a `TODO` header. A compiled binary carries the catalogue only if `locales/**` is in
  `[embed]`, and the guide says so.
- `docs/stdlib/i18n.md`: choosing the language, the keys and placeholders, overriding one message.
- `ob lint` warns (`W003`) about a signing secret written as a string literal in code.
- **The frozen public surface is recorded and tested** (`tests/surface.rs`, snapshot in
  `tests/snapshots/surface.txt`): the exports of every `ob:*` module, the `ctx` methods, the
  configuration keys per section and the CLI commands and flags. A removal or a rename fails
  `cargo test`; an intentional change is `UPDATE_SURFACE=1 cargo test --test surface` plus a
  reviewed diff and a CHANGELOG line. The methods of `ob:db` objects (connection, table, query,
  column builders) and of the router are checked by name, so they cannot disappear unnoticed.

## [0.9.0] - 2026-12-12

*Milestone 0.9.0, "stabilisation".*

### Added

- **`ob:admin` (experimental spike, DX-14)**: `admin.mount(app, { Items }, { guard = fn })` generates
  list, create, edit and delete pages from the table schema. A `guard` is required, forms carry the
  CSRF field, output is escaped and only the columns shown can be written. Not part of the stable
  `ob:*` surface; the [Admin UI](docs/guides/admin.md) page records the findings and recommends
  deciding after 1.0.
- **`Table:columns()`, `Table:table_name()` and `Table:primary_key()`** expose a table's schema to
  Lua (name, type, primary key, auto increment, `not_null`, `unique`, `default`, `references`).
- **Task-oriented guides** under [Guides](docs/guides/index.md): [Your First API](docs/guides/first-api.md)
  takes you from `ob init` to a running production binary on one page, with every command run as
  written, and [Authentication](docs/guides/authentication.md), [Testing](docs/guides/testing.md)
  and [Deploying](docs/guides/deploying.md) answer "what do I do next" for each task. They are
  bundled into the binary (`ob docs first-api`).

### Changed

- **Documentation is now checked by tests** (`tests/docs.rs`, part of `cargo test`): every relative
  link and `#anchor` resolves, every page is in the site menu and every menu entry has a page,
  `llms.txt` points only at real pages and lists every guide, stdlib and tooling page, and every
  `ob <command>` shown in a code block is a command `ob --help` knows. Fixes found by them:
  `docs/runtime/dx.md` taught `ob db make`, which does not exist (it is `ob g migration`);
  `llms.txt` was missing eighteen pages. Reference pages now point at the matching task guide.

### Fixed

- **The `--api` scaffold dropped `price`.** `ctx:validate` returns only the fields that have a rule,
  and `price` had none, so `POST /api/v1/items` stored `0`. The scaffold now validates `price`,
  answers validation and not-found errors with `ctx:problem`, and its tests cover both. Existing
  projects are unaffected; add `price = "number|min:0"` to your own rules if you copied the old route.
- The `ob:auth` reference showed `ctx:header("authorization")`, which does not exist; it now uses
  `ctx.headers["authorization"]`.
- **`auth.jwt_sign(payload, secret, { ttl = "24h" })` issued a token that never expires.** The
  option was read as a number only, so the documented duration string was dropped and the token
  had no `exp`. `ttl` now takes seconds or a duration string (`"15m"`, `"24h"`, `"7d"`), and a value
  that cannot be read (`"soon"`, `-5`, `true`) is an error instead of a silent non-expiring
  token. **Tokens already issued this way have no expiry**: rotate the signing secret if that matters.
- A route file that returns a table with only a `loader` (a page without `action`) loaded its data
  only for some request shapes; `load` and `loader` are now read the same way everywhere.

### Deprecated

- Every deprecated item is now registered in one place and listed in the
  [Deprecations](docs/guides/deprecations.md) guide with its replacement, the version that
  deprecated it, and the version that removes it (2.0 for all). New: the `jwt_sign` option
  `expires_in` (use `ttl`), the `loader` export of a route file (use `load`), and password hashes
  in the legacy `ob_sha256$` format (they still verify; re-hash on login with `crypto.needs_rehash`).
  A test keeps the registry and the guide in step.

## [0.8.0] - 2026-12-12

*Milestone 0.8.0, "operating it".*

### Added

- **`ctx:problem(status, detail?, opts?)`** sends the same problem document from your own routes,
  with `code`, `type`, `title` and any other key as extension members. See
  [Error Responses](docs/guides/error-responses.md) and the [Problem Types](docs/problems/index.md).
- **`ob config show [--json]`** prints the resolved configuration (files merged, placeholders
  filled, environment overrides applied) with secrets and URL credentials masked.
- **`ob test --database <url>` and `--reset`.** Run the suite against SQLite, PostgreSQL or MySQL
  (credentials are never printed). `--reset` drops every table and re-applies the migrations before
  each test file; it needs `--database` and is refused in production. Validated on SQLite and
  PostgreSQL 16; the MySQL drop statements have not been run against a real server yet.
- **Built-in health endpoints.** Every app answers `GET /_orbita/health` (liveness) and
  `GET /_orbita/ready` (readiness: database, queue and cache, 503 when one is down) with no code;
  `?verbose=1` lists each subsystem. They are served before middleware and user routes. The
  deploy guides (Docker, Kubernetes, Fly.io/Railway/Render, Konvey) now use them.
- **Deprecation warnings.** One mechanism prints `deprecated: X will be removed in 2.0, use Y` to
  stderr, once per item per process. TypeLua libraries can call `ob.deprecate(what, instead,
  removed_in?)`; `ORBITA_NO_DEPRECATIONS=1` silences them. First use: the `window_secs` option of
  `router.rate_limit` (use `window`).
- **`ob db prepare [--no-seed]`** opens the database, applies pending migrations and runs the seed
  script only when this run initialised the database. Safe to run repeatedly.

### Changed

- **BREAKING: framework errors for API clients are RFC 7807 `application/problem+json`.** 404, 405,
  500, CSRF and signed-URL failures (403), rate limiting (429) and oversize or slow request bodies
  (413, 408) answer with `{type, title, status, detail, instance}` (plus `code` and extensions such
  as `retry_after`) when the request is an API call: `Accept` includes `application/json`, or
  `Accept` is missing or `*/*` and the path is under `/api/` or the body is JSON. Browsers
  (`Accept: text/html`) keep the previous text and pages. What changes for clients: the 429 and 404
  bodies were plain text, the signed-URL 403 was `{"error":"invalid_or_expired_signature"}` (now
  `code`), and the development 500 JSON `{status, kind, error, file, line}` is now a problem
  document with `detail` instead of `error` (`kind`, `file`, `line` are extension members).
  In production a 500 has no `detail`.
- **BREAKING: invalid configuration now stops the app.** `ob run`, `ob test`, `ob routes`,
  `ob db ...`, `ob console` and `ob cmd` refuse to start when a built-in section has an unknown
  key (`[mail] hots`), a value of the wrong type (`[server] port = "abc"`), or a config file is not
  valid TOML, and list every problem. Before, these silently fell back to defaults (a type error
  discarded the whole file). Custom sections are still allowed. `ob doctor` reports them in
  `config schema`. To migrate, run `ob config show`, fix what it names, and remove misspelt keys.

### Fixed

- **`ob db migrate`, `rollback`, `status`, `prepare`, `migrate --generate` and `ob test --reset`
  panicked on PostgreSQL** ("Cannot start a runtime from within a runtime"): the synchronous
  client was called from the async runtime. These commands now run on a blocking thread (found by
  running them against PostgreSQL 16; SQLite was never affected).
- **`router.rate_limit({ window_secs = N })` ignored `N`.** The alias was read through an `or_else`
  that never ran (a missing key is `nil`, not an error), so the default window applied. It now sets
  the window and `Retry-After`.

## [0.7.0] - 2026-12-12

*Milestone 0.7.0, "the developer kit".*

### Added

- **All guides are bundled into the binary** (LB-01). `ob docs <topic>` prints the full guide for
  `ob:router`, `ob:db`, `ob:mongo`, `ob:cache`, `ob:auth`, `ob:cli`, `templates` and `typelua`
  (the other topics keep their summary); any guide is available by path or unique file name
  (`ob docs stdlib/db`, `ob docs testing-guide`), and `ob search` searches every guide. The blog is
  not bundled.
- **Project kit in the `--web` and `--api` scaffolds**: a `justfile` (`dev`, `up`, `doctor`,
  `test`, `check`, `migrate`, `build`, `down`), `docker-compose.yml` (PostgreSQL, plus optional
  Redis and MongoDB behind compose profiles, on shifted ports 5433 / 6380 / 27018), `infra/dev.sh`
  (starts PostgreSQL through Compose, migrates, then runs the app with the `dev` profile),
  `config.dev.toml`, a README with run / tests /
  configuration / structure sections, and `docs/decisions.md` with the first ADR, and four agent skills under
  `.agents/skills/` (`writing-orbita-apps`, `writing-orbita-db`, `testing-orbita`,
  `deploying-orbita`) that point at `ob docs` and the online guides. The web
  scaffold's network permission now includes `127.0.0.1:5433`, and the API scaffold gained a
  `compile` script.
- **`ob db migrate --generate [--name <name>]`** diffs the models (`conn:table(...)`, collected without
  touching the database) against the live SQLite / PostgreSQL / MySQL schema and writes a migration
  for new tables and new columns. Unsafe changes (`UNIQUE`, `PRIMARY KEY`, `NOT NULL` without a
  default, SQLite non-constant defaults) and database-only objects are reported as notes, never as
  SQL. Nothing is applied, and it refuses to run while migrations are pending.
- `ob g model Post title:string age:integer` — generates the model (typed schema DSL), a
  migration for the configured dialect and a passing test. Fields take `:required` / `:unique`.

## [0.6.0] - 2026-12-12

### Added

- `ob:mongo` — MongoDB document store with an ActiveRecord-style ORM. Collections act
  as models (`create`, `find`, `find_by`, `all`, `count`, `exists`, `update`, `toggle`,
  `destroy`), a fluent query builder (`where`, `where_like`, `where_regex`,
  `where_or_like`, `order_by`, `select`, `limit`, `offset`), aggregation pipelines,
  and index management. BSON filters accept both native operators (`$gt`, `$gte`,
  `$in`, `$or`, …) and SQL-style aliases (`>`, `>=`, `<`, `<=`, `=`, `!=`).
  Configured through `[mongo]` in `config.toml` or `MONGODB_URL` / `MONGODB_POOL_SIZE`.

- `ob doctor` — checks `ob.toml`, config files, production secrets, database / Redis /
  MongoDB reachability, pending migrations, `ob.lock` drift, the server port and git-ignored
  secrets. `--json` for CI, `--strict` to fail on warnings. Credentials are never printed.
- `ob routes` — prints the routing table (method, path, kind, source) without starting the
  server; `--json` for tooling.
- `orbita` library crate (`src/lib.rs`); `ob` is now a thin binary over it.
- `fuzz/`: eight `cargo-fuzz` targets with seed corpora, and a CI smoke job.
- Tests: 139 unit tests, 18 end-to-end CLI tests (`tests/cli.rs`), regression tests for the
  audit findings, contract tests that fail the build when a documented option or API is not
  implemented, and a CI coverage floor. Dependabot and a weekly `cargo audit` run.
- Documentation: `CONTRIBUTING.md`, a deploy checklist
  (`DEPLOY.md` in every scaffold), `cache.configure` and `Table:find_by`.

### Changed

- Internal reorganisation, no behaviour change: `router`, `stdlib`, `db`, `mongo` and
  `cache` are directory modules; `main.rs` dispatches to `src/commands/`; scaffold
  templates live in `templates/`; `js_compiler`, `storage` and `generator` are directory
  modules too, so no source file exceeds 800 lines. CI now enforces `cargo fmt`,
  `clippy -D warnings` and a 1000-line file budget.
- `ob:sqlite` and the SQLite backend of `ob:db` share one query implementation; `ob:sqlite`
  error messages now start with `ob:sqlite prepare|query|row`.

### Fixed

_Found by the new CLI end-to-end tests._

- **`ob init --api` produced a project whose own `ob test` failed.** `require("./model")` was
  never resolved against the calling file (only against the project root and `src/`), although
  `docs/runtime/modules.md` says it is. `./x` and `../x` now resolve relative to the file that
  calls `require`, and the module cache is keyed by the resolved path, so two `./model` in
  different folders no longer collide. The old root/`src/` lookup stays as a fallback.
- The API scaffold called `Items:order_by(...)`, which does not exist on a table; it now uses
  `Items:select():order_by("id", "desc")`.
- **`ob fmt` double-indented callbacks passed as call arguments** (`test("x", function()`), so
  freshly scaffolded projects failed `ob fmt --check`. The formatter now tracks one indent per
  opening *line*, ignores brackets and keywords inside strings and comments, understands Luau
  `if … then … else` expressions, method chains, `or`/`and`/`..` continuation lines and Luax
  markup blocks. Scaffolds are covered by tests; run `ob fmt` once on existing projects to pick
  up the new layout.

_Found by the new fuzz targets._

- The JS compiler panicked on non-ASCII input in an expression (a two-byte slice cut a
  multibyte character).
- The template compiler looped forever, growing memory, on a `/` that did not start `/>` inside
  an open HTML tag or a component tag (e.g. `<p x{{{ a }}}</b>`).

- **PostgreSQL connections no longer abort the process.** The `postgres` crate's
  synchronous API calls `block_on` on a private runtime, which panicked with
  *"Cannot start a runtime from within a runtime"* because Orbita's runtime is
  already a tokio runtime. The PostgreSQL pool now runs on a dedicated driver
  thread per connection, mirroring `ob:mongo`.
- **The PostgreSQL pool is concurrent again.** Routing every statement through a
  single driver thread serialised them: four parallel queries took 8.12s instead
  of 2.09s. Each connection has its own thread, with a fixed slot during
  transactions.
- **A wedged database connection can no longer hang a request forever.** The
  PostgreSQL driver waits with a 30s timeout and asks the server to cancel
  long-running statements.
- **Connections are validated eagerly.** `mongo.connect()` and `db.connect()` now
  fail immediately on a wrong host, port, password or TLS mode, with the real
  reason, instead of surfacing it on the first query.
- **`ob:db` no longer misplaces bound parameters on PostgreSQL.** A `?` inside a
  SQL comment or a dollar-quoted string was counted as a placeholder, shifting the
  numbering and binding parameters to the wrong columns.
- **Large BSON integers are no longer truncated.** An `Int64` above 2³¹−1 used to
  read back as `i32::MAX`; it is now surfaced exactly, as a number up to 2⁵³ and
  as a string beyond it.
- **`ob:mongo` results are bounded.** `find_all`, `all`, `where(...):all()` and
  `aggregate` return at most 1000 documents by default
  (`mongo.connect(uri, { default_limit = … })`).
- `ob:db` now rejects `mongodb://` URLs with a clear error instead of silently
  opening a SQLite file named `mongodb:`.
- `coll:find()` now takes an id only; use `find_one(filters)` for a single
  document and `find_all(filters)` for a list.
- `ob db --help` no longer claims the migrations are SQLite-only.
- The rate limit now honours the documented `window` option (only `window_secs`
  was read, so the value used by the scaffold and the guides was ignored);
  `window_secs` remains as an alias, and `window` also accepts a duration
  string such as `"1m"`.
- `app:mount_dir(dir)` now exists, as the documentation described: it mounts a
  directory of routes at their natural paths.

### Security

- **`require()` could read files outside the project** (`require("../../x")` or an absolute
  path). Specs with `..` segments that cannot be resolved next to the caller, and absolute
  paths, are now rejected. Only matters when the module name is built from untrusted input.

- **`ob.lock` records the executable bits of a package (`modes_sha256`).** The content hash
  covered names and bytes but not permissions, so flipping `+x` on a cached script went
  unnoticed (L-06). The new field is optional: existing locks keep working and are upgraded
  by the next `ob sync`; from then on a changed bit is refused. Unix only.

- **Dependency advisories cleared (`cargo audit`: 26 vulnerabilities → 0).** `lettre`
  0.11.26 (SMTP command and header injection, path traversal), `serde_json` 1.0.157
  (stack overflow on untrusted input), `rusqlite` 0.44 (bundled SQLite CVE) and
  `mongodb` 3.x (drops `hickory-proto` 0.25 with 17 DNS advisories). The minimum
  supported Rust version is now **1.94.1**. A `cargo audit` job runs in CI.
- **`router.cors` honours `origins`.** The documented allowlist was silently ignored
  and produced `Access-Control-Allow-Origin: *` (D-01). The request `Origin` is echoed
  only when listed; `methods`/`headers` accept lists; unknown options are an error.
- **Hardening of the remaining low-severity findings (L-01, L-04, L-05, L-08, L-09,
  L-10).** `http.fetch` has a 10 MiB body cap and timeouts; package downloads have a
  256 MiB cap, timeouts and refuse an https→http redirect; `[embed]` patterns cannot
  pull files from outside the project; storage and static paths are canonicalised so a
  symlink cannot escape; S3 presigned URLs are capped at 7 days.
- **`ob run` on Windows** caret-escapes every `cmd` metacharacter in script arguments.
- **Scaffolds ship `DEPLOY.md`**, a production checklist.
- A contract test fails the build when a documented security option is not read by the
  router.

- **PostgreSQL connections honour `sslmode`.** Every PostgreSQL connection used to
  travel in cleartext: the `postgres` crate's `NoTls` connector ignores
  `sslmode=require`, and there was no way to change it. Orbita now ships a TLS
  connector built on rustls — already in the dependency tree through `reqwest`, so
  no new dependency and no system OpenSSL. `disable`, `prefer`, `require`,
  `verify-ca` and `verify-full` are all honoured; `verify-*` rejects a server
  certificate that does not chain to a trusted root.
- **`ob:mongo` refuses server-side JavaScript.** `$where`, `$function`,
  `$accumulator` and `$eval` are rejected at any depth, and filters, update
  documents and aggregation stages are checked against allowlists — the counterpart
  of the identifier validation `ob:db` already had. Opt in explicitly with
  `mongo.connect(uri, { allow_server_side_js = true })`.
- **The development signing secret is generated, not public.** `ob:auth` used a
  hard-coded constant from the source tree to sign JWTs, session cookies and signed
  URLs. It now generates a random 32-byte secret on first use and stores it in
  `storage/.app_secret` with mode `0600`. Production still requires `APP_SECRET`.
- **The installer verifies the download.** `install.sh` checks the published
  SHA-256 before extracting anything, and refuses to install anything that is not
  a regular file.
- **The Tailwind binary is checksum-verified** against the release's
  `sha256sums.txt` before it is written to disk, and re-verified on every run.
- **The granular network allowlist works for every backend.** `mongodb://`,
  `postgres://`, `mysql://` and `redis://` all collapsed to the literal scheme
  prefix, so no host entry could ever match — apps with a database had to fall
  back to blanket `--allow-net`. Entries may now be a bare host, a `host:port` or a
  full URL.
- **"Production" means the same thing everywhere.** `ob:auth` read the resolved
  configuration while the router read `APP_ENV` directly, so an app configured
  through `config.toml` leaked stack traces and the dev profiler while still
  demanding an `APP_SECRET`.
- **The rate limit can no longer be bypassed with a forged header.** It keyed on
  `X-Forwarded-For`, which the client controls, so every request could claim a
  new identity — and the buckets were never evicted, so memory grew without
  bound. The identity is now the socket peer; the forwarded header is only
  honoured with an explicit `trust_proxy = true`, and expired buckets are
  evicted on every request.
- **Signed URLs always expire.** `create_signed_url` without `expires_in`
  produced a URL that never expired — a permanent bearer token that leaks into
  proxy logs, browser history and `Referer` headers. Every signed URL now
  carries an expiry (1 hour by default) and verification rejects a signature
  that has none.
- **The CSRF check can no longer be skipped with a content type.** Any request
  whose `Content-Type` contained `application/json` skipped the whole check, and
  `text/plain; application/json` is still a CORS-simple request that needs no
  preflight. The token is now required for every state-changing request; the
  only exemptions are stateless requests (`Authorization: Bearer`) and explicit
  `router.csrf({ exempt = { … } })` path prefixes. The token comparison is now
  constant-time, as the documentation always claimed.
- **Cookies are marked `Secure` by default** (except on loopback), so a session
  cookie no longer travels in cleartext.
- **`http.fetch` refuses to reach the machine itself.** The resolved destination
  is checked against loopback, private, link-local and cloud-metadata addresses,
  and redirects are policed with the same rule.
- **The embedded server has deadlines.** A request body trickled slowly no
  longer holds a connection open forever, a hanging handler is abandoned after
  60 s, and simultaneous connections are capped by a semaphore.
- **Redirects stay on the site by default.** `ctx:redirect()` accepts only
  relative paths; `//evil.com` is refused. External redirects need
  `{ allow_external = true }`.
- **A component can no longer inject raw HTML by accident.** A string returned
  by a component is escaped like any other value — `html.raw()` is the explicit
  opt-out. `html.escape_js()` and `html.escape_url()` were added for `<script>`
  and `href`/`src` contexts, and `ob lint` now reports raw interpolation (`{{{`)
  and components that return a markup string (`W002`) as warnings.
- **The CSRF token is now reachable from the browser.** The web scaffold
  publishes it in a `<meta name="csrf-token">` tag and the client runtime reads
  it, so `data-ob-post` / `data-ob-delete` actions keep working and islands can
  use the global `csrfToken` binding.
- **`ctx:redirect()` accepts same-origin absolute URLs.** A redirect to the
  application's own host is not an open redirect, so it no longer needs the
  `allow_external` opt-in; only a redirect to *another* host does.
- **A custom S3 endpoint must use `https://`**, and object keys are rejected if
  they try to escape the bucket prefix.
- **The package cache is re-verified on a cache hit.** The cache directory is
  addressed by the hash of its content, but that only proves where it was put —
  a tampered cache was materialised while `ob.lock` still reported a matching
  hash. The cached copy is now re-hashed and evicted on any mismatch.
- **The CSRF check can no longer be skipped with a content type.** Any request
  whose `Content-Type` contained `application/json` skipped the whole check, and
  `text/plain; application/json` is still a CORS-simple request that needs no
  preflight. The token is now required for every state-changing request; the
  only exemptions are stateless requests (`Authorization: Bearer`) and explicit
  `router.csrf({ exempt = { … } })` path prefixes. The token comparison is now
  constant-time, as the documentation always claimed.

## [0.5.0]

### Added

- `ob:db` — unified multi-driver SQL layer for SQLite (bundled WAL pool), PostgreSQL
  (pooled) and MySQL, with ActiveRecord shortcuts, a `JOIN` DSL, and a typed schema
  builder.
- `ob:cli` — subcommand parser and terminal UI (`box`, `table`, `progress`, `ask`,
  `confirm`, `choose`), plus `ob cmd <name>` for project-local commands.
- `ob:cache` — three-layer caching: compiled template cache, HTTP `ETag` / `304`, and
  pluggable Memory / SQLite / Redis drivers.
- `ob:auth` — HS256 JWT, signed cookies, policies and gates, `ob g auth`.
- Durable workflows (`ob:workflow`), queues and cron (`ob:queue`, `ob:cron`), storage
  with local and S3/R2 drivers (`ob:storage`), and mail (`ob:mail`).
- `ob build --compile` — single-file executable bundling the runtime, TypeLua sources,
  templates and assets.
- Spring Boot-style TOML profiles (`config.<profile>.toml`), automatic `.env` loading
  with strict `OS env → .env → TOML` precedence, and `${VAR:default}` interpolation.
- AI agent tooling: `ob docs`, `ob search`, `llms.txt`, and `ob init --agent-init`.

[Unreleased]: https://github.com/k-wrk/Orbita/compare/v0.9.27...HEAD
[0.9.27]: https://github.com/k-wrk/Orbita/compare/v0.9.26...v0.9.27
[0.9.26]: https://github.com/k-wrk/Orbita/compare/v0.9.25...v0.9.26
[0.9.25]: https://github.com/k-wrk/Orbita/compare/v0.9.24...v0.9.25
[0.9.24]: https://github.com/k-wrk/Orbita/compare/v0.9.23...v0.9.24
[0.9.23]: https://github.com/k-wrk/Orbita/compare/v0.9.22...v0.9.23
[0.9.22]: https://github.com/k-wrk/Orbita/compare/v0.9.21...v0.9.22
[0.9.21]: https://github.com/k-wrk/Orbita/compare/v0.9.20...v0.9.21
[0.9.20]: https://github.com/k-wrk/Orbita/compare/v0.9.19...v0.9.20
[0.9.19]: https://github.com/k-wrk/Orbita/compare/v0.9.17...v0.9.19
[0.9.17]: https://github.com/k-wrk/Orbita/compare/v0.9.16...v0.9.17
[0.9.16]: https://github.com/k-wrk/Orbita/compare/v0.9.14...v0.9.16
[0.9.14]: https://github.com/k-wrk/Orbita/compare/v0.9.13...v0.9.14
[0.9.13]: https://github.com/k-wrk/Orbita/compare/v0.9.12...v0.9.13
[0.9.12]: https://github.com/k-wrk/Orbita/compare/v0.9.11...v0.9.12
[0.9.11]: https://github.com/k-wrk/Orbita/compare/v0.9.10...v0.9.11
[0.9.10]: https://github.com/k-wrk/Orbita/compare/v0.9.9...v0.9.10
[0.9.9]: https://github.com/k-wrk/Orbita/compare/v0.9.8...v0.9.9
[0.9.8]: https://github.com/k-wrk/Orbita/compare/v0.9.7...v0.9.8
[0.9.7]: https://github.com/k-wrk/Orbita/compare/v0.9.6...v0.9.7
[0.9.6]: https://github.com/k-wrk/Orbita/compare/v0.9.5...v0.9.6
[0.9.5]: https://github.com/k-wrk/Orbita/compare/v0.9.4...v0.9.5
[0.9.4]: https://github.com/k-wrk/Orbita/compare/v0.9.3...v0.9.4
[0.9.3]: https://github.com/k-wrk/Orbita/compare/v0.9.2...v0.9.3
[0.9.2]: https://github.com/k-wrk/Orbita/compare/v0.9.1...v0.9.2
[0.9.1]: https://github.com/k-wrk/Orbita/compare/v0.9.0...v0.9.1
[0.9.0]: https://github.com/k-wrk/Orbita/compare/v0.8.0...v0.9.0
[0.8.0]: https://github.com/k-wrk/Orbita/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/k-wrk/Orbita/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/k-wrk/Orbita/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/k-wrk/Orbita/releases/tag/v0.5.0
