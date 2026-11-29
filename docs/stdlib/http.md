# `ob:http` (Serve & Fetch)

`ob:http` provides an async HTTP client (`fetch`) and a native HTTP/1.1 server (`serve`) powered by **Tokio**.

> **Required permission:** `--allow-net` (or scoped, e.g. `--allow-net=127.0.0.1:3000,api.github.com`).

## `http.serve(opts, handler)`

Starts an HTTP server and invokes `handler(req)` for each incoming request.

### Options (`opts`)

Pass either a port number (binds to `127.0.0.1`) or a table:

- `host` (`string`, default `"127.0.0.1"`)
- `port` (`number`, default `3000`)
- `max_requests` (`number?`, optional — handy for automated tests)

### Request Object (`req`)

- `req.method` — `"GET"`, `"POST"`, etc.
- `req.path` — request path (e.g. `"/api/users"`).
- `req.query` — parsed query parameters table.
- `req.query_string` — raw query string.
- `req.headers` — lowercase header map.
- `req.body` — request body as string.

### Handler Return Values

Your handler may return:

1. A **string** (`200 OK`, automatically sets `text/html` if it starts with `<`).
2. A **`.luax` / `ob:html` VNode** (automatically rendered as `text/html; charset=utf-8`).
3. A **response table** `{ status = 200, headers = { ... }, body = "..." }`.

```lua
local http = require("ob:http")
local json = require("ob:json")

http.serve({ host = "127.0.0.1", port = 3000 }, function(req)
    if req.path == "/api/health" then
        return {
            status = 200,
            headers = { ["Content-Type"] = "application/json" },
            body = json.encode({ ok = true, runtime = "Orbita" }),
        }
    end
    return { status = 404, body = "Not Found" }
end)
```

## `http.fetch(url, opts?)`

Performs an async HTTP request using `reqwest` with native `rustls` TLS.

```lua
local http = require("ob:http")

local resp = http.fetch("https://api.github.com/repos/k-wrk/Orbita", {
    method = "GET",
    headers = { ["Accept"] = "application/vnd.github+json" },
})

if resp.ok then
    local data = resp.json()
    print("Repo:", data.full_name, "Status:", resp.status)
end
```
