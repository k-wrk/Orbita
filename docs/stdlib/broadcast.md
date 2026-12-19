# Real-Time Broadcasting (`ob:broadcast`)

While raw WebSockets (`ob:http`) and SSE (`ctx:sse()`) give you low-level connections, **`ob:broadcast`** adds a high-level **channel, room, authorization, and presence** layer right inside the Orbita binary — no external Reverb or Pusher server required.

> **Workers:** with `workers > 1` (or `"auto"`) each worker keeps its own subscribers, and the parent process relays what
> is published so that `broadcast.to(...)` reaches the clients of every worker, in the order it was published. Presence
> lists are shared too, and a worker that dies takes its members off them. `broadcast.to(...)` still returns the number
> of subscribers **in the worker that ran it**. The relay joins the workers of one machine; several machines need
> something outside Orbita. See [Workers](../runtime/cluster.md).

## Channel Types

| Prefix | Who can subscribe? | Extra capabilities |
| :--- | :--- | :--- |
| `public:<name>` | Anyone | Fast pub/sub fan-out |
| `private:<name>` | Authorized clients only | Runs `broadcast.authorize(...)` callback on subscribe |
| `presence:<name>` | Authorized clients only | Tracks online members + emits `presence.joined` / `presence.left` |

---

## Server Setup (Routes, Webhooks, Jobs → Browser)

```lua
local http = require("ob:http")
local router = require("ob:router")
local broadcast = require("ob:broadcast")

-- 1. Authorize private & presence channels
broadcast.authorize("private:order.*", function(req, order_id)
    -- Return true/false (or a member table for presence channels)
    return req.query_string:find("token=secret") ~= nil
end)

broadcast.authorize("presence:room.*", function(req, room_id)
    return { id = "u_42", name = "Alice" }
end)

local app = router.new()

-- 2. Publish from ANY route, webhook, background job, or durable workflow
app:post("/webhooks/pix", function(ctx)
    local payload = ctx.body
    broadcast.to("private:order." .. tostring(payload.order_id), "payment.confirmed", {
        status = "paid",
        amount = payload.amount,
    })
    return ctx:json({ ok = true })
end)

-- 3. Attach the built-in broadcast WebSocket handler
http.serve({
    port = 3000,
    ws = broadcast.ws_handler(),
}, app:handler())
```

---

## Browser Client Protocol

```js
const ws = new WebSocket("ws://127.0.0.1:3000/ws?token=secret");

ws.onopen = () => {
  ws.send(JSON.stringify({ action: "subscribe", channel: "private:order.42" }));
};

ws.onmessage = (e) => {
  const msg = JSON.parse(e.data);
  if (msg.event === "payment.confirmed") {
    console.log("Payment confirmed!", msg.data);
  }
};
```

---

## Testing with `broadcast.fake()`

```lua
local broadcast = require("ob:broadcast")

test("broadcasts payment confirmation", function()
    broadcast.fake()
    broadcast.to("private:order.42", "payment.confirmed", { status = "paid" })
    assert(broadcast.assert_sent("private:order.42", "payment.confirmed"))
    broadcast.restore()
end)
```
