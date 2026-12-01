# Recipe: Resilient Webhooks (Signature Verification + `ob:queue` Retries)

Two rules for production webhooks:
1. **Inbound webhooks:** verify the signature, persist/enqueue the payload immediately, and return `200 OK` fast so the provider does not time out.
2. **Outbound webhooks:** never send HTTP webhooks inline during a user request — push them to `ob:queue` so transient partner outages are retried automatically with exponential backoff.

---

## 1. Receiving & Verifying Inbound Webhooks

```lua
local crypto = require("ob:crypto")
local queue  = require("ob:queue")
local env    = require("ob:env")

local q = queue.open()
local WEBHOOK_SECRET = env.get("WEBHOOK_SECRET") or "dev-secret"

app:post("/webhooks/payments", function(ctx)
    local sig = ctx.headers["x-webhook-signature"]
    local raw_body = ctx.body or ""

    -- Verify SHA-256 signature over secret + raw payload
    local expected = crypto.sha256(WEBHOOK_SECRET .. "." .. raw_body)
    if not sig or sig ~= expected then
        return ctx:json({ error = "invalid signature" }, 401)
    end

    local payload, err = ctx:json_body()
    if err or type(payload) ~= "table" then
        return ctx:json({ error = "invalid json" }, 400)
    end

    -- Enqueue for async processing and respond immediately
    local job_id = q:push("process_payment_event", payload, {
        queue       = "webhooks",
        max_retries = 5,
    })

    return ctx:json({ received = true, job_id = job_id }, 200)
end)
```

---

## 2. Delivering Outbound Webhooks with Retries

```lua
local http   = require("ob:http")
local json   = require("ob:json")
local crypto = require("ob:crypto")
local queue  = require("ob:queue")
local cron   = require("ob:cron")
local log    = require("ob:log")

local q = queue.open()

-- Enqueue from any service after committing a DB transaction:
local function emit_webhook(url: string, secret: string, event_name: string, data: any)
    q:push("deliver_outbound_webhook", {
        url    = url,
        secret = secret,
        event  = event_name,
        data   = data,
    }, {
        queue       = "outbound_webhooks",
        max_retries = 5, -- retries at +2s, +4s, +8s, +16s, +32s
    })
end

-- Background worker loop:
cron.every(1, function()
    q:process_once({
        deliver_outbound_webhook = function(job)
            local body = json.encode({
                event = job.event,
                data  = job.data,
            })
            local sig = crypto.sha256(job.secret .. "." .. body)
            local resp = http.fetch(job.url, {
                method = "POST",
                headers = {
                    ["Content-Type"]        = "application/json",
                    ["X-Webhook-Signature"] = sig,
                },
                body = body,
            })
            if not resp.ok then
                log.warn("outbound webhook failed", { url = job.url, status = resp.status })
                error("partner returned HTTP " .. tostring(resp.status))
            end
            log.info("outbound webhook delivered", { url = job.url, event = job.event })
        end,
    }, { queue = "outbound_webhooks", limit = 20 })
end)
```
