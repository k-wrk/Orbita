---
name: orbita
description: Idiomatic patterns for building, testing, and operating Orbita (ob) full-stack Luau/TypeLua web applications.
---

# Orbita Idiomatic Patterns

## 1. Routing & Context
```lua
local router = require("ob:router")
local context = require("ob:context")
local log = require("ob:log")

local app = router.new()

app:use(function(ctx, next)
    context.add("request_id", ctx.headers["x-request-id"] or "req-" .. tostring(os.time()))
    return next()
end)

app:get("/api/health", function(ctx)
    log.info("healthcheck") -- automatically includes request_id from ob:context
    return ctx:json({ ok = true })
end)
```

## 2. Testing In-Process (Zero TCP Ports)
```lua
local queue = require("ob:queue")
local mail = require("ob:mail")

test("creates order and queues email", function()
    queue.fake()
    mail.fake()

    local res = app:test_request("POST", "/api/orders", {
        json = { item_id = 1, qty = 2 },
    })

    assert(res.status == 201)
    assert(mail.assert_sent("user@example.com"))
    queue.restore()
    mail.restore()
end)
```

## 3. Durable Workflows (`ob:workflow`)
Use `ob:workflow` for multi-step flows that must survive restarts or wait hours/days:
```lua
local wf = require("ob:workflow")

wf.define("onboarding", function(run, user)
    run:step("welcome_mail", function()
        mail.send({ to = user.email, subject = "Welcome", template = "views/welcome.html", data = user })
        return { sent = true }
    end)
    run:sleep("3d")
    run:step("checkin", function()
        mail.send({ to = user.email, subject = "How is it going?", html = "<p>Need help?</p>" })
    end)
end)
```

## 4. Storage & Mail
- Use `ob:storage` (`storage.disk("local")` or `storage.disk("s3")`) instead of raw `ob:fs` for user uploads.
- Use `ob:mail` with `MAIL_DRIVER=smtp` (works with Mailtrap, Mailpit, SES) or `MAIL_DRIVER=resend`.
- Use `ob:broadcast` for realtime updates (`public:`, `private:`, `presence:` channels).
