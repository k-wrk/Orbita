---
name: testing-orbita
description: Use when writing or running tests in an Orbita project (`*_test.tyl`, `ob test`). Covers the matchers, in-process requests, fakes for mail and queues, and the database setup.
---

# Testing Orbita apps

Reference: https://k-wrk.github.io/Orbita/tooling/testing/ and `ob search test`.

## Run

```bash
ob test                       # every *_test.tyl / *_test.lua / *.test.tyl
ob test src/apps/items/items_test.tyl   # one file
ORBITA_DB=:memory: ob test --allow-env=ORBITA_DB --allow-read=.   # isolated in-memory SQLite
```

## Write

```lua
local create_app = require("@src/app")

describe("items", function()
    test("lists items", function()
        local app = create_app()
        local res = app:handle({ method = "GET", path = "/api/v1/items", headers = {} })
        expect(res.status).to_be(200)
    end)
end)
```

- Matchers: `to_be`, `to_equal` (deep), `to_be_truthy`, `to_be_falsy`. Plain `assert(...)` works too.
- Requests run in-process (`app:handle` / `app:test_request`): no port, no network, fast.
- Fake side effects instead of sending them: `mail.fake()` / `queue.fake()`, then
  `mail.assert_sent(...)`, and always `restore()` afterwards.
- Each test file gets its own copy of the migrated database: create what it needs, and use whatever table names you like.
  Do not depend on another file's data or on test order.
- Realtime: `broadcast.connect({ user = ... })` is a client; `client:subscribe(ch)`, then `broadcast.to(...)`, then
  `client:wait(1)` and `client:received()`. `broadcast.collect_sse(response, { max = 3 })` reads a streaming SSE route.
- Read results with `ob test --json` (`ok`, `passed`, `failed`, `summary.not_verified`).

## Habits

- A bug fix starts with a failing test that reproduces it.
- `ob g model` and `ob g app` write a passing test next to the code. Extend it, do not delete it.
- Finish with `ob fmt --check && ob lint && ob test`, and tell the user what the summary says was not verified.
