# Testing

How to test an Orbita app, in the order you will need it. For CLI flags and assertions, see the
[Test Runner Reference](../tooling/testing.md).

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

Each test file also gets **its own copy** of the migrated database, so two files can create the same table or insert
the same row without meeting. A file that needs rows (a seed) creates them itself; nothing carries over from another
file. (Tests inside one file share that file's database.)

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

## 5b. Test realtime delivery

`broadcast.connect(request?)` stands in for a browser's WebSocket: it subscribes through the same authorizers a real
socket meets, so you can publish once and assert what each user received.

```lua
local broadcast = require("ob:broadcast")

test("both people in the room see the message", function()
    local ana = broadcast.connect({ user = { id = 1 } })
    local bia = broadcast.connect({ user = { id = 2 } })
    ana:subscribe("room.7")
    bia:subscribe("room.7")

    broadcast.to("room.7", "message", { text = "hello" })

    assert(ana:wait(1) and bia:wait(1))            -- wait(count, timeout_ms = 1000)
    assert(bia:received("room.7")[1].data.text == "hello")
end)

test("a private channel refuses the wrong user", function()
    local bia = broadcast.connect({ user = { id = 2 } })
    local ok, why = bia:subscribe("private:orders.1")   -- false, "unauthorized"
    assert(ok == false)
end)
```

For a server-sent-events route that streams (`ctx:sse(function(emit) ... end)`), read it without a network:

```lua
local resp = app:handle({ method = "GET", path = "/stream", query = {} })
local items = broadcast.collect_sse(resp, { max = 3, timeout_ms = 500 })
assert(items[1].event == "hello")
```

Use channel names that are yours alone: the hub is shared by the whole process. Call `client:close()` at the end
of a test that joins a presence channel.

## 5c. Read the result in a program

`ob test --json`, `ob lint --json` and `ob db status --json` print one JSON document and nothing else on stdout; the
exit code is the same as in text mode. Lists share a shape, `{ ok, items: [{ name, status, message }] }`, and
`ob test` adds `passed`, `failed` and `skipped` (always 0: there is no skip yet). Each ends with
`summary: { verified, not_verified }`, in plain words, so a script or an agent can say what the run did **not** prove
(for example "behaviour in a browser: no test drove a page"). The text output of `ob test` and `ob lint` ends with the
same sentence.

## 6. Check the rest before you push

```bash
ob fmt --check
ob lint
ob doctor
ORBITA_DB=:memory: ob test
```

`just check` runs the same in a scaffolded project ([Project Kit](../tooling/project-kit.md)).

## 7. Built-in Fakes (`ob:mail` & `ob:storage`)

When testing workflows that send emails or upload files, switch to in-memory fakes so tests never touch external SMTP servers or S3 buckets:

```lua
local mail = require("ob:mail")
local storage = require("ob:storage")

mail.fake()
storage.fake("uploads")
-- Run your route/service, then assert against captured emails & stored files.
```

## 8. Testing CLI Commands

Pass an explicit `args` array to `app:run({ ... })` and assert on the handler's return value:

```lua
local cli = require("ob:cli")
local ops = require("@src/commands/ops")

describe("Ops CLI", function()
    test("hash subcommand returns 64-char SHA-256 digest", function()
        local app = cli.new("ops", "0.1.0")
        app:command("hash", "Hash file", {
            { name = "file", flag = "--file", type = "string", default = "ob.toml" },
        }, ops.hash_file)

        local digest = app:run({ "hash", "--file=ob.toml" })
        expect(#digest).to_be(64)
    end)
end)
```

**See also:** [Test Runner Reference](../tooling/testing.md) · [Integration Testing](../cookbook/testing-complex-apps.md) · [Request Lifecycle](../fullstack/lifecycle.md)
