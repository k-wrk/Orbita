# Background Jobs (`ob:queue`) & Scheduler (`ob:cron`)

Real-world systems should never block an HTTP response waiting on emails, webhooks, PDF generation, or third-party APIs. Orbita ships a **SQLite WAL-backed persistent job queue (`ob:queue`)** and an **async scheduler (`ob:cron`)** inside the binary — no Redis, Sidekiq, or Celery required.

---

## `ob:queue` — Persistent Background Job Queue

> **Required permissions:** `--allow-read` and `--allow-write` on your database path (or none for `":memory:"` in tests).

`ob:queue` creates and manages an indexed `_orbita_jobs` table inside your SQLite database (in WAL mode with `busy_timeout=5000`).

### Opening a Queue

```lua
local queue = require("ob:queue")

-- Uses the database path from config.toml / $ORBITA_DB automatically:
local q = queue.open()

-- Or specify an explicit path / in-memory DB for tests:
local test_q = queue.open(":memory:")
```

### Enqueuing Jobs (`q:push`)

```lua
local job_id = q:push("send_welcome_email", {
    user_id = 42,
    email   = "ana@example.com",
}, {
    queue       = "mailers", -- optional (default: "default")
    delay       = 10,        -- optional seconds before first run (default: 0)
    max_retries = 5,         -- optional retry limit (default: 3)
})
```

### Processing Jobs (`q:process_once`)

Register a table mapping `job_type -> function(payload)`. Each failing handler is automatically retried with **exponential backoff** ($2^{\text{attempt}}$ seconds, capped at 256s). Once `attempts > max_retries`, the job transitions to `status = 'failed'` with `last_error` preserved for inspection.

```lua
local processed = q:process_once({
    send_welcome_email = function(payload)
        -- Call SMTP / Resend / Postmark via ob:http.fetch(...)
        print("Sending welcome email to", payload.email)
    end,
    deliver_webhook = function(payload)
        local http = require("ob:http")
        local resp = http.fetch(payload.url, {
            method  = "POST",
            headers = { ["Content-Type"] = "application/json" },
            body    = payload.body,
        })
        if not resp.ok then
            error("webhook failed with status " .. tostring(resp.status))
        end
    end,
}, {
    queue = "default",
    limit = 25, -- max jobs per batch (1..500, default: 10)
})
```

### Job Lifecycle & Stats (`q:stats`)

```mermaid
stateDiagram-v2
    [*] --> pending : q:push()
    pending --> running : q:process_once()
    running --> done : handler succeeds
    running --> pending : error & attempts <= max_retries (exponential backoff)
    running --> failed : error & attempts > max_retries
```

```lua
local st = q:stats("default")
-- { pending = 3, running = 0, done = 128, failed = 1 }
```

---

## `ob:cron` — Async Scheduler

`ob:cron` schedules non-blocking periodic tasks directly on Orbita's Tokio runtime.

### API Reference

| Function | Signature | Description |
| :--- | :--- | :--- |
| `cron.every(secs, fn, opts?)` | `(number, () -> nil, table?) -> boolean` | Runs `fn` every `secs` seconds in the background. `opts`: `{ max_runs?: number, immediate?: boolean }`. |
| `cron.sleep(secs)` | `(number) -> nil` | Async non-blocking sleep inside coroutines/handlers. |

### Combining `ob:queue` + `ob:cron` in One Server

```lua
-- src/main.tyl
local http   = require("ob:http")
local router = require("ob:router")
local queue  = require("ob:queue")
local cron   = require("ob:cron")
local log    = require("ob:log")

local q = queue.open()

-- Poll and process background jobs every 1 second without blocking HTTP
cron.every(1, function()
    local n = q:process_once({
        send_receipt = function(p)
            log.info("receipt sent", { order_id = p.order_id })
        end,
    }, { limit = 50 })
    if n > 0 then
        log.info("processed batch", { count = n })
    end
end)

-- Nightly cleanup every 6 hours
cron.every(6 * 3600, function()
    log.info("running periodic cleanup")
end)

local app = router.new()
    :post("/api/orders", function(ctx)
        local body, err = ctx:json_body()
        if err then return ctx:json({ error = err }, 400) end
        local job_id = q:push("send_receipt", { order_id = body.id })
        return ctx:json({ queued = true, job_id = job_id }, 202)
    end)

http.serve({ host = "0.0.0.0", port = 8080 }, app:handler())
```

> [!TIP]
> **Multi-Core Tip:** When running `http.serve({ workers = 4 })`, avoid spawning 4 duplicate cron loops by guarding your scheduler with `env.get("ORBITA_WORKER_ID") == nil or env.get("ORBITA_WORKER_ID") == "1"` (or run a dedicated worker process `ob run src/worker.tyl`).
