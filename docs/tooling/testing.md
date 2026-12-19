# Test Runner (`ob test`)

> New to testing in Orbita? Start with the task guide: [Testing](../guides/testing.md).

## Introduction

Testing shouldn't require installing Jest, Vitest, or a test runner plugin. Orbita includes a **fast, zero-config test runner (`ob test`)** built right into the CLI — complete with `test()`, `expect()` matchers, in-memory HTTP testing (`app:test_request()`), and in-memory SQLite (`:memory:`).

---

## Writing Your First Test

`ob test` automatically discovers every file matching `*_test.tyl`, `*.test.tyl`, `*_test.lua`, or `*.test.lua` inside your project:

```lua
-- src/apps/issues/issues_test.tyl
local create_app = require("@src/app")

test("GET / renders the issues dashboard", function()
    local app = create_app()
    local res = app:test_request("GET", "/")

    expect(res.status):to_be(200)
    expect(res.body):to_contain("Issues")
end)

test("GET /api/v1/health returns ok JSON", function()
    local app = create_app()
    local res = app:test_request("GET", "/api/v1/health")

    expect(res.status):to_be(200)
    expect(res.body):to_contain('"ok":true')
end)
```

Run your entire suite (using `[permissions]` from `ob.toml` automatically):

```bash
ob test
```

Run a single test file or directory:

```bash
ob test src/apps/issues/issues_test.tyl
```

Run only some tests with `--filter`. The text is compared, case-insensitively, with each test's name;
a test file whose path contains it runs completely:

```bash
ob test --filter "404"          # tests with 404 in the name
ob test --filter issues_test    # every test of the files whose path contains issues_test
```

A filter that matches nothing exits with status 1, so a typo cannot pass a CI job.

### Automatic Migrations, Watch Mode & Coverage

- **Migrations:** when `migrations/` contains `.sql` files, `ob test` applies them once before the first test file (using an ephemeral temporary SQLite file when `[database].path` is `:memory:`). Pass `--no-migrate` if your tests build their own schema by hand.
- **Watch mode:** pass `--watch` (`-w`) to re-run tests whenever a source or test file changes (Ctrl+C exits cleanly):

```bash
ob test --watch
```

- **One database for the whole run:** the test files of one `ob test` run share the same database, and each file starts from what the previous one left. A row a test creates (a project named "Pages") is still there for the next file, so give test data names of its own or look it up by id, and clean up what a later file would trip over.
- **Line coverage:** pass `--coverage` to print per-file line coverage for `.tyl`/`.lua` files (route files included, test files left out of the numbers), and optionally `--lcov <file>` to emit an LCOV report (zero overhead when omitted):

```bash
ob test --coverage
ob test --coverage --lcov coverage.lcov
```

---

## Built-In `expect()` Matchers

| Matcher | Description | Example |
| :--- | :--- | :--- |
| `:to_be(val)` | Strict equality (`==`) | `expect(res.status):to_be(200)` |
| `:to_equal(tbl)` | Deep structural equality (tables & primitives) | `expect(tags):to_equal({ "a", "b" })` |
| `:to_be_truthy()` | Value is neither `false` nor `nil` | `expect(user):to_be_truthy()` |
| `:to_be_falsy()` | Value is `false` or `nil` | `expect(err):to_be_falsy()` |
| `:to_be_nil()` | Value is `nil` | `expect(Issues:find(999)):to_be_nil()` |
| `:to_contain(sub)` | String substring or list membership | `expect(res.body):to_contain("Welcome")` |
| `:to_throw()` | Function raises a runtime error | `expect(function() error("boom") end):to_throw()` |

---

## In-Memory HTTP & Auth Testing (`app:test_request`)

Because `app:test_request(method, path, opts?)` invokes your full middleware pipeline and router **directly in memory** (zero TCP sockets, zero port conflicts), integration tests run in milliseconds:

```lua
local auth = require("ob:auth")
local json = require("ob:json")
local create_app = require("@src/app")

test("POST /api/v1/items creates a record with valid JWT", function()
    local app = create_app()
    local token = auth.jwt_sign({ sub = 1, role = "admin" })

    local res = app:test_request("POST", "/api/v1/items", {
        headers = {
            Authorization  = "Bearer " .. token,
            ["Content-Type"] = "application/json",
        },
        body = json.encode({ name = "Keyboard", price = 149.90 }),
    })

    expect(res.status):to_be(201)
    expect(res.body):to_contain("Keyboard")
end)
```

---

## Isolating Databases in Tests (`config.test.toml`)

`ob test` runs under the `test` environment unless `APP_ENV` is already set, so a
`config.test.toml` next to `config.toml` applies on its own. `ob init --api` and `--web` write one:

```toml
[database]
url = ":memory:"
```

```bash
ob test                    # uses config.test.toml
APP_ENV=staging ob test    # an explicit APP_ENV is respected
```

For MongoDB, give the profile its own database, for example `[mongo] url = "mongodb://127.0.0.1:27017/app_test"`.
When a project uses a database but has no `config.test.toml`, `ob test` prints one warning naming the
database it is about to use.

Your tests run completely in RAM with zero disk state left behind! For deeper patterns (mail fakes, storage fakes, fixtures), see the **[Testing Deep Dive](../guides/testing-guide.md)**.

---

## Running the Suite Against a Real Database (`--database`, `--reset`)

SQLite in memory is fast, but production may run PostgreSQL or MySQL, and the two differ (types,
`AUTOINCREMENT`, constraints). Run the same suite against the real engine:

```bash
ob test --database postgres://orbita:orbita@127.0.0.1:5433/orbita_test
ob test --database mysql://root:root@127.0.0.1:3306/orbita_test
ob test --database storage/suite_test.db     # a SQLite file works too
```

`--database` overrides `DATABASE_URL`, `ORBITA_DB` and `config.toml` for this run. The URL is printed
without credentials (`Using database: postgres://127.0.0.1:5433/orbita_test`).

Suites share that database, so state leaks from one file to the next. Add `--reset` to give every
test file a clean schema:

```bash
ob test --database postgres://orbita:orbita@127.0.0.1:5433/orbita_test --reset
```

Before each file, `--reset` **drops every table** in the target (including the migration ledger and
the cache and queue tables) and re-applies `migrations/`. Tests that create their own tables with
`conn:create_tables(...)` keep working, because the models run when each file loads.

Safeguards, because this deletes data:

- `--reset` is only accepted together with `--database`, so it can never wipe the database your
  config points at by accident.
- It is refused when `APP_ENV` is `production`.
- It only accepts a database whose name contains `test` (`orbita_test`, `suite_test.db`); anything
  else, such as `storage/app.db` or `postgres://.../orbita`, is refused before anything is touched.
- Point it at a database made for tests. `just up` starts one on port 5433 (`docker-compose.yml`);
  create a separate `orbita_test` database there rather than resetting the development one.
- An in-memory SQLite target is left alone: every connection already has its own.
