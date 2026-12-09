# Testing Deep Dive

Orbita includes a built-in, zero-config test runner (`ob test`) that discovers `*_test.tyl`, `*_test.lua`, `*.test.tyl`, and `*.test.lua` files automatically. Because `ob:router` supports **in-process dispatch** (`app:handle(req)`) and `ob:db` supports **`:memory:` SQLite**, an entire fullstack test suite runs in milliseconds without opening sockets or leaving temporary files behind.

---

## 1. Isolating the Database (`ORBITA_DB=:memory:`)

Never run automated tests against your development database (`storage/app.db`). Instead, override `ORBITA_DB` in your test script:

```bash
ORBITA_DB=:memory: ob test --allow-env=ORBITA_DB --allow-read=.
```

Every test file gets a fast, clean SQLite database in RAM.

---

## 2. Testing Fullstack Web Routes (`--web`)

Separate `src/app.tyl` (which returns `create_app()`) from `src/main.tyl` (which calls `http.serve(app:handler())`). Then test full SSR pages, layouts, `{{ asset(...) }}` URLs, redirects, and flash messages directly:

```lua
local create_app = require("@src/app")

describe("Home & Static Assets", function()
    test("GET / renders HTML layout with versioned stylesheet", function()
        local app = create_app()
        local res = app:handle({ method = "GET", path = "/", headers = {} })
        expect(res.status).to_be(200)
        assert(res.body:find("/public/styles.css?v=", 1, true) ~= nil)
    end)

    test("Static assets honor If-None-Match with 304 Not Modified", function()
        local app = create_app()
        local first = app:handle({ method = "GET", path = "/public/styles.css", headers = {} })
        expect(first.status).to_be(200)

        local second = app:handle({
            method = "GET",
            path = "/public/styles.css",
            headers = { ["If-None-Match"] = first.headers["ETag"] },
        })
        expect(second.status).to_be(304)
    end)
end)
```

---

## 3. Testing Authenticated JSON APIs (`--api`)

Exercise JWT issuance, Policy/Gate authorization (`403`), validation (`422`), and transactional rollbacks (`409`) end to end:

```lua
local json = require("ob:json")
local create_app = require("@src/app")

describe("Protected API", function()
    test("rejects unauthenticated writes with 403 and accepts admin JWT", function()
        local app = create_app()

        local denied = app:handle({
            method = "POST",
            path = "/api/v1/products",
            headers = { ["content-type"] = "application/json" },
            body = '{"sku":"ORB-1","name":"Keyboard","price":99,"stock":5}',
        })
        expect(denied.status).to_be(403)

        local tok_res = app:handle({
            method = "POST",
            path = "/api/v1/auth/token",
            headers = { ["content-type"] = "application/json" },
            body = '{"email":"admin@orbita.dev","role":"admin"}',
        })
        local token = json.decode(tok_res.body).token

        local ok = app:handle({
            method = "POST",
            path = "/api/v1/products",
            headers = {
                ["content-type"] = "application/json",
                ["authorization"] = "Bearer " .. token,
            },
            body = '{"sku":"ORB-1","name":"Keyboard","price":99,"stock":5}',
        })
        expect(ok.status).to_be(201)
    end)
end)
```

---

## 4. Testing CLI Commands (`--cli`)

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

---

## 5. Using Built-in Fakes (`ob:mail` & `ob:storage`)

When testing workflows that send emails or upload files, switch to in-memory fakes so tests never touch external SMTP servers or S3 buckets:

```lua
local mail = require("ob:mail")
local storage = require("ob:storage")

mail.fake()
storage.fake("uploads")
-- Run your route/service, then assert against captured emails & stored files!
```

**See also:** [Test Runner Reference](../tooling/testing.md) · [Request Lifecycle](../fullstack/lifecycle.md)
