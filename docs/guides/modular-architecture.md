# Modular Monolith & Layered Architecture

When a system grows beyond a few endpoints — multiple teams, dozens of tables, business rules, background jobs, and both Web SSR + REST APIs — structure matters more than micro-optimizations.

Orbita is designed around the **Modular Monolith** pattern (inspired by Django Apps and Clean Architecture): keep everything in a single fast binary, but enforce strict boundaries between domain apps and layers.

---

## Recommended Directory Layout for Complex Systems

```text
my-platform/
├── ob.toml
├── config.toml
├── migrations/
│   ├── 001_create_users.sql
│   ├── 002_create_organizations.sql
│   └── 003_create_invoices.sql
├── public/
│   └── styles.css
└── src/
    ├── main.tyl                  # Composition root: middlewares, mounts, cron, server
    ├── shared/
    │   ├── errors.tyl            # Domain errors + RFC 7807 Problem+JSON helper
    │   ├── auth_middleware.tyl   # Session / API key / RBAC guards
    │   └── http_helpers.tyl      # Pagination & response envelopes
    └── apps/
        ├── auth/
        │   ├── model.tyl         # Users & Sessions tables
        │   ├── service.tyl       # Login, Argon2id hashing, token rotation
        │   └── routes/
        │       └── login.tyl / login.html
        ├── billing/
        │   ├── model.tyl         # Invoices & Payments tables (ob:db)
        │   ├── policy.tyl        # Authorization rules (can_view_invoice, etc.)
        │   ├── service.tyl       # Pure business logic & transactions
        │   ├── jobs.tyl          # ob:queue handlers (send_invoice_pdf, webhooks)
        │   ├── components/
        │   │   └── invoice_row/
        │   └── routes/
        │       ├── _layout.html
        │       ├── index.tyl / index.html
        │       └── [id].tyl / [id].html
        └── api_v1/
            └── routes.tyl        # Programmatic JSON API mounted at /api/v1
```

---

## Layer Responsibilities

```mermaid
flowchart LR
    Req["HTTP Request"] --> MW["Middlewares (Auth, Metrics, Rate Limit)"]
    MW --> Route["Route / Controller (Parse & Validate)"]
    Route --> Policy["Policy (Authorization / RBAC)"]
    Route --> Service["Service (Business Rules & Transactions)"]
    Service --> Model["Model / ob:db (Persistence)"]
    Service --> Queue["ob:queue (Async Side Effects)"]
    Service --> Cache["ob:cache (Read-Through + Invalidation)"]
```

1. **Routes (`routes/*.tyl`)**: Thin transport adapters. Parse `ctx.params`, `ctx.query`, `ctx:validate(...)`, call a Service, and return `ctx:json(...)` or template data. **Never write raw SQL or complex business rules inside routes.**
2. **Services (`service.tyl`)**: Own domain invariants, multi-table `conn:transaction(...)` blocks, cache invalidation (`cache.delete_prefix`), and enqueuing background jobs (`q:push`). Services have **zero dependency on `ctx` or HTTP**.
3. **Policies (`policy.tyl`)**: Pure functions checking permissions (`policy.can_refund(user, invoice)`), reusable across Web routes, REST APIs, and CLI scripts.
4. **Models (`model.tyl`)**: Declarative `ob:db` table definitions and reusable query methods.

---

## Example: Service Layer with Transaction + Cache Invalidation + Queue

```lua
-- src/apps/billing/service.tyl
local db_mod = require("ob:db")
local cache  = require("ob:cache")
local queue  = require("ob:queue")
local log    = require("ob:log")

local Invoices = require("apps/billing/model")
local conn     = db_mod.default()
local q        = queue.open()

local BillingService = {}

function BillingService.create_invoice(org_id: number, amount_cents: number, customer_email: string)
    if amount_cents <= 0 then
        return nil, { code = "INVALID_AMOUNT", message = "Amount must be positive", status = 422 }
    end

    local invoice
    conn:transaction(function()
        invoice = Invoices:create({
            org_id       = org_id,
            amount_cents = amount_cents,
            status       = "pending",
        })
        -- Enqueue email delivery inside the same workflow
        q:push("send_invoice_email", {
            invoice_id = invoice.id,
            email      = customer_email,
        }, { max_retries = 5 })
    end)

    -- Invalidate cached summaries for this organization
    cache.delete_prefix("billing:org:" .. tostring(org_id) .. ":")
    log.info("invoice_created", { invoice_id = invoice.id, org_id = org_id })

    return invoice, nil
end

return BillingService
```

---

## Centralized API Error Handling (Problem+JSON)

Standardize API error responses across all apps using a shared helper:

```lua
-- src/shared/errors.tyl
local Errors = {}

function Errors.problem(ctx, status: number, title: string, detail: string, code: string?)
    return ctx:json({
        type   = "https://api.example.com/errors/" .. (code or "error"),
        title  = title,
        status = status,
        detail = detail,
        req_id = ctx.request_id,
    }, status)
end

return Errors
```

---

## Composition Root (`src/main.tyl`)

Wire all apps, middlewares, background jobs, and observability in one clean entrypoint:

```lua
-- src/main.tyl
local http   = require("ob:http")
local router = require("ob:router")
local env    = require("ob:env")
local cron   = require("ob:cron")

local billing_jobs = require("apps/billing/jobs")
local api_v1       = require("apps/api_v1/routes")

local app = router.new()
    :static("/public", "public")
    :use(router.metrics({ path = "/metrics" }))
    :use(router.security_headers({ hsts = env.get("APP_ENV") == "production" }))
    :use(router.rate_limit({ max = 30, window_secs = 60, path_prefix = "/auth" }))
    :mount("/auth", "src/apps/auth/routes")
    :mount("/billing", "src/apps/billing/routes")

api_v1.register(app)

-- Run queue worker only on worker #1 (or single-process mode)
local wid = env.get("ORBITA_WORKER_ID")
if not wid or wid == "1" then
    cron.every(1, billing_jobs.process_batch)
end

http.serve(app:handler())
```
