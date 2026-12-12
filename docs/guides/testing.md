# Testing

How to test an Orbita app, in the order you will need it. The reference is
[Test Runner](../tooling/testing.md); the long version of everything here is the
[Testing Deep Dive](testing-guide.md).

## 1. Write a test

A test file ends in `_test.tyl` (or `_test.lua`) and sits next to the code it covers. `ob g model`
and `ob init` already write some.

```lua
local create_app = require("@src/app")

describe("items", function()
    test("an unknown item is a 404 problem document", function()
        local app = create_app()
        local res = app:handle({ method = "GET", path = "/api/v1/items/999999", headers = {} })
        expect(res.status).to_be(404)
    end)
end)
```

`app:handle({ method, path, headers, body })` runs a request through your routes and middleware in
the same process. No server, no port.

```bash
ob test                      # everything
ob test src/models           # one folder or file
```

## 2. Keep tests off your development data

By default a test uses whatever database `config.toml` names, which is your development file. Point
tests at an in-memory database:

```bash
ORBITA_DB=:memory: ob test
```

Every test file then starts from an empty SQLite database. Put it in `[scripts]` so nobody forgets:

```toml
[scripts]
test = "ORBITA_DB=:memory: ob test"
```

## 3. Test a JSON request

```lua
local json = require("ob:json")

local res = app:handle({
    method = "POST",
    path = "/api/v1/items",
    headers = { ["content-type"] = "application/json" },
    body = '{"name":"Widget","price":9.5}',
})
expect(res.status).to_be(201)
expect(json.decode(res.body).item.price).to_be(9.5)
```

Errors from your own code and from the framework are [problem documents](error-responses.md): assert
on `status`, `code` and `title`, not on message text.

## 4. Test authentication

Sign a token in the test and send it. See [Authentication](authentication.md#5-test-it).

Tests do not touch your development data. `ob test` runs under the `test` environment (unless you
set `APP_ENV` yourself), so `config.test.toml` applies, and the scaffold's one puts the tests on an
in-memory database:

```toml title="config.test.toml"
[database]
url = ":memory:"
```

For MongoDB give the tests their own database (`[mongo] url = "mongodb://127.0.0.1:27017/app_test"`).
A project without `config.test.toml` gets a warning that names the database the tests are about to use.

## 5. Test against the database you deploy on

SQLite behaves differently from PostgreSQL and MySQL (types, `ALTER`, locking). Before a release,
run the suite on the real thing:

```bash
ob test --database postgres://user:pass@127.0.0.1:5432/app_test --reset
```

`--reset` drops every table and re-applies the migrations before each test file, so suites never see
each other's rows. It needs `--database`, refuses to run in production, and only accepts a database
whose name contains `test` (`app_test`, `suite_test.db`). Credentials are never printed.

## 6. Check the rest before you push

```bash
ob fmt --check
ob lint
ob doctor
ORBITA_DB=:memory: ob test
```

`just check` runs the same in a scaffolded project ([Project Kit](../tooling/project-kit.md)).

## When a test is hard to write

Time, mail, files and queues have fakes so tests stay fast and deterministic: see
[Using Built-in Fakes](testing-guide.md#5-using-built-in-fakes-obmail-obstorage) and
[Testing Complex Apps](../cookbook/testing-complex-apps.md).
