# Real-Time: WebSockets & Server-Sent Events (SSE)

Orbita supports real-time communication natively inside `ob:http` and `ob:router` with zero external brokers or Node/Socket.IO sidecars.

---

## WebSockets (RFC 6455)

Pass a `ws` handler function to `http.serve(opts, handler)`. Whenever a client sends an HTTP `Upgrade: websocket` request, Orbita performs the RFC 6455 handshake via `hyper-tungstenite` and invokes `ws(socket, req)` inside an async Tokio task.

With `workers > 1`, every worker is its own process and holds only its own connections. A message you write to a
socket yourself reaches only the clients of that worker; a message published with `ob:broadcast` reaches the clients of
every worker, see [Real-Time Broadcasting](broadcast.md).

### Socket API (`socket`)

| Method | Signature | Description |
| :--- | :--- | :--- |
| `socket:send(msg)` | `(string) -> boolean` | Sends a UTF-8 text frame asynchronously. |
| `socket:recv()` | `() -> string \| nil` | Awaits the next text/binary message. Returns `nil` when the client disconnects. |
| `socket:close()` | `() -> nil` | Sends a clean WebSocket Close frame. |

### Request Info (`req`)

- `req.path` — upgrade path (e.g. `"/ws/chat"`)
- `req.query_string` — raw query string (e.g. `"room=general&token=abc"`)
- `req.remote_addr` — client IP address
- `req.headers` — the headers of the upgrade request, names in lower case (`req.headers.origin`)
- `req.cookies` — its cookies, so a `private:` authorizer can read the same session cookie as the pages

A browser sends the cookies of the site on a WebSocket opened from any other site too: when you
authorize by cookie, compare `req.headers.origin` with `req.headers.host`.

### Example: Authenticated WebSocket Server + HTTP API

```lua
-- src/main.tyl
local http   = require("ob:http")
local router = require("ob:router")
local json   = require("ob:json")
local log    = require("ob:log")

local app = router.new()
    :get("/health", function(ctx)
        return ctx:json({ ok = true })
    end)

local function handle_ws(socket, req)
    log.info("ws connected", { path = req.path, ip = req.remote_addr })

    socket:send(json.encode({
        type = "welcome",
        path = req.path,
    }))

    while true do
        local raw = socket:recv()
        if not raw then
            break
        end

        local ok, msg = pcall(json.decode, raw)
        if ok and type(msg) == "table" then
            if msg.type == "ping" then
                socket:send(json.encode({ type = "pong" }))
            else
                socket:send(json.encode({
                    type = "ack",
                    echo = msg.text or "",
                }))
            end
        else
            socket:send(json.encode({ type = "error", message = "invalid json" }))
        end
    end

    log.info("ws disconnected", { ip = req.remote_addr })
end

http.serve({
    host = "0.0.0.0",
    port = 8080,
    ws = handle_ws,
}, app:handler())
```

---

## Server-Sent Events (`ctx:sse`)

For one-way server-to-client updates (order status feeds, live notifications, progress updates, AI token streams), use `ctx:sse(events)` on `ob:router`.

Orbita automatically sets:
- `Content-Type: text/event-stream; charset=utf-8`
- `Cache-Control: no-store`
- `X-Accel-Buffering: no` *(disables Nginx response buffering automatically)*

### Streaming Events Over Time

Pass a producer function `function(emit)` to stream events live as they are produced. `emit(event)` pushes one event immediately and returns `false` if the client has disconnected. Periodic `: keep-alive` comments are sent every 15 seconds by default (set `keep_alive = 0` to disable):

```lua
local cron = require("ob:cron")

app:get("/api/orders/:id/stream", function(ctx)
    return ctx:sse(function(emit)
        for step = 1, 5 do
            if not emit({ id = tostring(step), event = "status", data = { step = step } }) then
                return
            end
            cron.sleep(1)
        end
    end, { keep_alive = 15 })
end)
```

### One-Shot Event Format

Pass a string, a single event table, or an array of event tables:

```lua
app:get("/api/orders/:id/stream", function(ctx)
    local order_id = ctx.params.id
    return ctx:sse({
        { id = "1", event = "status", data = { order_id = order_id, step = "validated" }, retry = 3000 },
        { id = "2", event = "status", data = { order_id = order_id, step = "paid" } },
        { id = "3", event = "done",   data = "completed" },
    })
end)
```

Rendered wire format:

```text
id: 1
event: status
retry: 3000
data: {"order_id":"42","step":"validated"}

id: 2
event: status
data: {"order_id":"42","step":"paid"}

id: 3
event: done
data: completed
```

### Consuming SSE in the Browser

```javascript
const es = new EventSource("/api/orders/42/stream");
es.addEventListener("status", (e) => {
  const payload = JSON.parse(e.data);
  console.log("Order step:", payload.step);
});
es.addEventListener("done", () => es.close());
```

---

## Nginx Reverse Proxy Configuration

When running WebSockets and SSE behind Nginx, enable HTTP/1.1 upgrades and disable proxy buffering:

```nginx
location /ws/ {
    proxy_pass http://127.0.0.1:8080;
    proxy_http_version 1.1;
    proxy_set_header Upgrade $http_upgrade;
    proxy_set_header Connection "upgrade";
    proxy_set_header Host $host;
    proxy_read_timeout 3600s;
}

location /api/ {
    proxy_pass http://127.0.0.1:8080;
    proxy_http_version 1.1;
    proxy_set_header Connection "";
    proxy_buffering off;
}
```
