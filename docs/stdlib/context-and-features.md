# Scoped Context, Feature Flags & Signed URLs

## 1. Scoped Context (`ob:context`)

`ob:context` stores request-scoped or job-scoped metadata (such as `request_id`, `tenant_id`, `user_id`) without threading a context object through every helper function.

Every `ob:http` request automatically runs inside an isolated `ob:context`, and **`ob:log` automatically attaches active context fields** to every log line.

```lua
local context = require("ob:context")
local log = require("ob:log")

app:use(function(ctx, next)
    context.add("request_id", ctx.headers["x-request-id"] or "req-1")
    context.add("tenant_id", "acme")
    return next()
end)

app:get("/api/orders", function(ctx)
    -- Automatically includes { request_id = "req-1", tenant_id = "acme" } in JSON logs!
    log.info("listing orders", { count = 12 })
    return ctx:json({ ok = true })
end)
```

---

## 2. Feature Flags (`ob:feature`)

`ob:feature` supports rule-based flags, persistent per-user/global overrides (backed by SQLite WAL), and deterministic percentage rollouts.

```lua
local feature = require("ob:feature")

-- Dynamic resolver
feature.define("new_checkout", function(user)
    return user and user.plan == "pro"
end)

if feature.active("new_checkout", current_user) then
    -- render new checkout
end

-- Persistent overrides
feature.activate("new_checkout", "user:42")
feature.deactivate("new_checkout", "user:42")
feature.forget("new_checkout", "user:42")

-- Deterministic 25% rollout (SHA-256 bucket — same user always gets the same cohort)
if feature.rollout("beta_dashboard", 25, current_user.id) then
    -- show beta dashboard
end
```

---

## 3. Signed URLs (`ob:router`)

Create tamper-proof HMAC-SHA256 URLs with expiration for email verification links, team invites, and temporary downloads:

```lua
local router = require("ob:router")
local secret = "super-secret-app-key"

local invite_url = router.signed_url("/invites/accept", {
    query = { invite_id = 99 },
    expires_in = "24h", -- supports s, m, h, d or seconds
    secret = secret,
})

-- Verify manually:
assert(router.verify_signed(invite_url, secret) == true)

-- Or protect a route directly with middleware (returns 403 on tamper or expiry):
app:get("/invites/accept", router.require_signed(secret), function(ctx)
    return ctx:json({ accepted = ctx.query.invite_id })
end)
```
