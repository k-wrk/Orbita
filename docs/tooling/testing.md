# Test Runner (`ob test`)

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

Create a `config.test.toml` profile pointing `[database].url = ":memory:"` and run:

```bash
APP_ENV=test ob test
```

Your tests run completely in RAM with zero disk state left behind! For deeper patterns (mail fakes, storage fakes, fixtures), see the **[Testing Deep Dive](../guides/testing-guide.md)**.
