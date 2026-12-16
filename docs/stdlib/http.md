# HTTP Server & Client (`ob:http`)

## Introduction

`ob:http` is Orbita's native networking engine powered by **Hyper 1.x**, **Tokio**, and **Reqwest (`rustls`)**. It gives you both a production-grade **HTTP/1.1 & HTTP/2 server (`http.serve`)** with WebSocket and multi-core `SO_REUSEPORT` worker support, and a connection-pooled **async HTTP client (`http.fetch`)** with zero OpenSSL system dependencies.

!!! note "Required Permission"
    Both `http.serve` and `http.fetch` require `--allow-net` (or `[permissions].net` in `ob.toml`), scoped to specific hosts/ports if desired (e.g. `net = ["127.0.0.1:3000", "api.github.com"]`).

---

## Starting a Server (`http.serve`)

In most fullstack and API projects, you pass your `ob:router` handler directly to `http.serve`:

```lua
-- src/main.tyl
local http = require("ob:http")
local create_app = require("@src/app")

local app = create_app()

-- 1-argument mode: reads HOST/PORT from OS env -> .env -> config.toml -> 127.0.0.1:3000
http.serve(app:handler())
```

### Built-In Engine Guarantees
Every `http.serve` instance includes these production features out of the box:
- **HTTP/1.1 (Keep-Alive, Chunked) & HTTP/2**: Negotiated automatically per connection.
- **Slowloris Protection**: Enforces a 15-second `header_read_timeout` on incoming connections.
- **Payload Protection (`max_body_size`)**: Rejects oversized bodies (default **10 MiB**) with `413 Payload Too Large` before allocating TypeLua memory.
- **Automatic Gzip Compression**: Compresses HTML, JSON, CSS, and JS responses automatically when clients send `Accept-Encoding: gzip` (disable via `compress = false` or `ORBITA_COMPRESS=0` if Nginx/Cloudflare already compresses at the edge).
- **Multi-Core `SO_REUSEPORT` Workers**: Pass `workers = 4` (or set `ORBITA_WORKERS=4`) to spawn N independent worker processes balanced at the OS kernel level.
- **Graceful Shutdown**: Catches `SIGINT` (`Ctrl+C`) and `SIGTERM`, stops accepting new connections, and drains all in-flight requests cleanly before exiting.

### Server Options (`opts`)

```lua
http.serve({
    host               = "0.0.0.0",
    port               = 8080,
    workers            = 4,
    max_body_size      = 10 * 1024 * 1024, -- 10 MiB
    compress           = true,
    compress_min_bytes = 1024,
    -- tls = { cert = "certs/fullchain.pem", key = "certs/privkey.pem" },
    -- ws = function(socket, req) ... end, -- RFC 6455 WebSockets
}, app:handler())
```

### Native TLS

Pass a PEM certificate chain and private key either in `http.serve` or in `config.toml` to serve
HTTPS directly (with automatic HTTP/1.1 and HTTP/2 ALPN negotiation via `rustls`):

```lua
http.serve({
    host = "0.0.0.0",
    port = 443,
    tls  = {
        cert = "/etc/certs/fullchain.pem",
        key  = "/etc/certs/privkey.pem",
    },
}, app:handler())
```

```toml
# config.toml
[server]
host = "0.0.0.0"
port = 443
tls_cert = "/etc/certs/fullchain.pem"
tls_key = "/etc/certs/privkey.pem"
```

`ob doctor` validates the configured PEM certificate and key files before you deploy. Orbita does not
obtain or renew certificates (no ACME): use certbot, Caddy or your platform, and point the paths at the
files they write.

---

## Low-Level Handler Mode

For tiny microservices or custom proxies where you don't need `ob:router`, pass a raw `function(req)` directly to `http.serve`:

```lua
local http = require("ob:http")
local json = require("ob:json")

http.serve({ port = 3000 }, function(req)
    if req.method == "GET" and req.path == "/healthz" then
        return {
            status  = 200,
            headers = { ["Content-Type"] = "application/json" },
            body    = json.encode({ ok = true, runtime = "Orbita" }),
        }
    end

    return { status = 404, body = "Not Found" }
end)
```

### Request Fields (`req`)
- `req.method` — HTTP verb (`"GET"`, `"POST"`, `"PUT"`, etc.).
- `req.path` — Normalized URL path (e.g. `"/api/v1/items"`).
- `req.query` — Parsed query string table (`?page=2` → `req.query.page == "2"`).
- `req.query_string` — Raw query string.
- `req.headers` — Lowercase header map.
- `req.body` — Binary-safe request body string.
- `req.remote_addr` — Client IP address.

---

## Making Outbound Requests (`http.fetch`)

`http.fetch(url, opts?)` uses a shared, connection-pooled Rust HTTP client (`reqwest` + `rustls`) so repeated calls to external APIs reuse TLS sessions automatically:

```lua
local http = require("ob:http")
local json = require("ob:json")

-- GET request with headers
local resp = http.fetch("https://api.github.com/repos/k-wrk/Orbita", {
    method  = "GET",
    headers = {
        ["Accept"]     = "application/vnd.github+json",
        ["User-Agent"] = "Orbita-App/1.0",
    },
})

if resp.ok then
    local repo = resp.json()
    print(`{repo.full_name} — {repo.stargazers_count} stars`)
else
    print(`Request failed with HTTP {resp.status}: {resp.body}`)
end

-- POST JSON payload
local created = http.fetch("https://api.example.com/v1/events", {
    method  = "POST",
    headers = {
        ["Authorization"] = "Bearer " .. api_token,
        ["Content-Type"]  = "application/json",
    },
    body = json.encode({ event = "invoice.paid", amount = 4990 }),
})
```

### Response Fields (`resp`)
- `resp.status` (`number`) — HTTP status code (`200`, `201`, `404`, `500`, ...).
- `resp.ok` (`boolean`) — `true` when `200 <= status < 300`.
- `resp.headers` (`table`) — Lowercase response headers.
- `resp.body` (`string`) — Raw response body.
- `resp.json()` (`function`) — Decodes `resp.body` into a Lua table.

### Limits and Safety

`http.fetch` is hardened because the URL often comes from user input:

- **SSRF guard** — the *resolved* destination is checked. Loopback, private (RFC 1918), link-local and cloud-metadata addresses (e.g. `169.254.169.254`) are refused, including after redirects.
- **`allow_private = true`** — an explicit, per-call opt-out of the SSRF guard for a sidecar or a local service
  (`http.fetch("http://127.0.0.1:8080/health", { allow_private = true })`). The `--allow-net` host list still applies,
  only `http` and `https` are accepted, and redirects are **not followed** for such a call. Never set it from user input.
- **Body cap** — responses larger than **10 MiB** raise an error (checked against `Content-Length` and while streaming).
- **Timeouts** — 10 s to connect, 60 s in total.
