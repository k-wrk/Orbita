# Durable Workflows (`ob:workflow`)

`ob:workflow` brings **Durable Workflows** natively into the Orbita runtime: multi-step business processes written as plain sequential Luau functions that **survive crashes, deploys, restarts, and sleeps lasting days** without re-executing already completed steps.

## Why Built-in Durable Workflows Matter

In most ecosystems, durable execution requires deploying and operating a separate distributed orchestrator such as **Temporal**, **Inngest**, or a custom Redis + state-machine cluster.

In Orbita, `ob:workflow` builds directly on top of the **SQLite WAL engine and `ob:queue` foundation introduced in `v0.3.0`**:

* **Zero external infrastructure:** No Temporal cluster, no Redis broker, no third-party SaaS lock-in — everything runs inside your single `ob` binary.
* **Automatic step memoization:** Every `run:step(key, fn)` persists its JSON result in `_orbita_workflow_steps`. If the process restarts at step 3, steps 1 and 2 are replayed from SQLite without charging a credit card or sending an email twice.
* **Zero-cost long sleeps:** `run:sleep("3d")` saves a `wake_at` timestamp in SQLite and immediately releases the worker thread/memory. Your app can redeploy 20 times during those 3 days and resume right on schedule.
* **Human-in-the-loop & webhooks:** `run:wait("approved", { timeout = "48h" })` suspends the workflow until an external HTTP webhook, admin action, or `workflow.signal(...)` delivers the payload.

---

## Complete Example: Order Fulfillment & Follow-Up

```lua
local workflow = require("ob:workflow")
local mail = require("ob:mail")

workflow.define("order_fulfillment", function(run, order)
    -- 1. Idempotent payment charge (never re-runs after succeeding)
    local charge = run:step("charge_card", function()
        return { charge_id = "ch_" .. tostring(order.id), paid = true }
    end, { retries = 3 })

    -- 2. Send confirmation email
    run:step("send_receipt", function()
        mail.send({
            to = order.email,
            subject = "Order #" .. tostring(order.id) .. " confirmed",
            template = "views/emails/receipt.html",
            data = { order = order, charge = charge },
        })
        return { sent = true }
    end)

    -- 3. Sleep for 3 days without holding any memory or thread
    run:sleep("3d")

    -- 4. Wait for an external signal (e.g. delivery webhook or manager approval)
    local delivery = run:wait("package_delivered", { timeout = "14d", default_nil = true })

    if delivery then
        run:step("ask_review", function()
            mail.send({
                to = order.email,
                subject = "How was your order?",
                html = "<p>Leave a review for order #" .. tostring(order.id) .. "</p>",
            })
            return { asked = true }
        end)
    end

    return { ok = true, charge_id = charge.id }
end)
```

---

## Starting, Signaling, and Polling

```lua
local workflow = require("ob:workflow")
local cron = require("ob:cron")

-- Start a workflow (executes immediately until completion or first sleep/wait)
local run_id = workflow.start("order_fulfillment", {
    id = 1042,
    email = "buyer@example.com",
    total = 9900,
})

-- Inspect current state and completed steps
local info = workflow.status(run_id)
-- info.status -> "sleeping" | "waiting" | "running" | "completed" | "failed"
-- info.steps  -> { "charge_card", "send_receipt" }

-- Wake up a waiting workflow from a webhook or controller
workflow.signal(run_id, "package_delivered", { carrier = "FedEx" })

-- Background ticker to wake sleeping/timed-out workflows
cron.every(5, function()
    workflow.tick(50)
end)
```

---

## API Reference

| Function | Description |
| :--- | :--- |
| `workflow.configure(db_path)` | Sets the SQLite database path (defaults to `ORBITA_DB` or `storage/app.db`). |
| `workflow.define(name, fn)` | Registers a workflow handler `function(run, input)`. |
| `workflow.start(name, input?, opts?)` | Creates and starts a run, returning `run_id`. Pass `{ run_now = false }` to defer execution to `workflow.tick()`. |
| `workflow.signal(run_id, event, payload?, opts?)` | Delivers an event payload to a `run:wait(event)` call and resumes the run. |
| `workflow.resume(run_id)` | Manually resumes a run and returns its new status string. |
| `workflow.tick(limit?)` | Polls due runs (`running` or `sleeping`/`waiting` whose `wake_at <= now`) and advances them. |
| `workflow.status(run_id)` | Returns `{ id, name, status, wake_at, waiting_event, output, error, steps }`. |
| `run:step(key, fn, opts?)` | Memoized step with optional `{ retries = N }` and exponential backoff. |
| `run:sleep(duration)` | Suspends execution for `"30s"`, `"15m"`, `"2h"`, `"3d"`, or numeric seconds. |
| `run:wait(event, opts?)` | Suspends until `workflow.signal(run_id, event, payload)` arrives. Supports `{ timeout = "48h", default_nil = true }`. |
