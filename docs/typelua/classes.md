# Classes & OOP (`ob.class`)

## Introduction

In most Orbita apps, **plain modules (`service.tyl`, `model.tyl`) and typed tables** are all you need — they are lightweight, composable, and zero-ceremony. However, when you are modeling stateful domain objects (such as a shopping cart, a state machine, a custom HTTP client, or a reusable formatter), Orbita includes a clean, ergonomic class helper built right into the runtime: **`ob.class`**.

You don't need to wire `setmetatable({}, cls)` boilerplate by hand — `ob.class()` gives you constructors (`init`), callable instantiation (`ClassName(...)`), methods, and single inheritance out of the box.

---

## Defining a Class

Call `ob.class()` to create a new class, define an `init(self, ...)` constructor, and attach methods using colon (`:`) syntax:

```lua
local Invoice = ob.class()

function Invoice:init(id: number, customer: string, amount_cents: number)
    self.id           = id
    self.customer     = customer
    self.amount_cents = amount_cents
    self.paid         = false
end

function Invoice:mark_paid()
    self.paid = true
end

function Invoice:formatted_total(): string
    return string.format("$%.2f", self.amount_cents / 100)
end

-- Instantiate by calling the class directly!
local inv = Invoice(101, "Acme Corp", 49900)
print(inv:formatted_total()) --> "$499.00"
inv:mark_paid()
print(inv.paid)              --> true
```

---

## Inheritance (`ob.class(BaseClass)`)

Pass a parent class to `ob.class(Parent)` to inherit all of its methods and override or extend behavior cleanly:

```lua
local Notifier = ob.class()

function Notifier:init(channel: string)
    self.channel = channel
end

function Notifier:send(message: string): string
    return `[{self.channel}] {message}`
end

-- Subclass extending Notifier
local EmailNotifier = ob.class(Notifier)

function EmailNotifier:init(recipient: string)
    -- Call parent constructor explicitly
    Notifier.init(self, "email")
    self.recipient = recipient
end

function EmailNotifier:send(message: string): string
    local base = Notifier.send(self, message)
    return `{base} -> {self.recipient}`
end

local mail = EmailNotifier("ada@orbita.dev")
print(mail:send("Deploy succeeded!"))
--> "[email] Deploy succeeded! -> ada@orbita.dev"
```

---

## Real-World Example: Stateful Service Client

`ob.class` shines when encapsulating configuration (base URL, API key, default headers) across multiple calls:

```lua
-- src/shared/stripe_client.tyl
local http = require("ob:http")
local json = require("ob:json")

local StripeClient = ob.class()

function StripeClient:init(api_key: string)
    self.api_key  = api_key
    self.base_url = "https://api.stripe.com/v1"
end

function StripeClient:headers()
    return {
        ["Authorization"] = `Bearer {self.api_key}`,
        ["Content-Type"]  = "application/json",
    }
end

function StripeClient:get_customer(customer_id: string)
    local res = http.fetch(`{self.base_url}/customers/{customer_id}`, {
        method  = "GET",
        headers = self:headers(),
    })
    if res.status ~= 200 then
        return nil, `Stripe API returned {res.status}`
    end
    return json.decode(res.body), nil
end

return StripeClient
```

Usage in any service:

```lua
local config       = require("ob:config")
local StripeClient = require("@shared/stripe_client")

local stripe = StripeClient(config.get("stripe.secret_key", ""))
local customer, err = stripe:get_customer("cus_123")
```

---

## When to Use Classes vs. Plain Modules

| Prefer a **Plain Module (`local M = {}`)** when... | Prefer **`ob.class()`** when... |
| :--- | :--- |
| Writing stateless services (`IssueService.create(...)`) | You need multiple independent instances with their own state |
| Writing route handlers (`load(ctx)` / `action(ctx)`) | Wrapping external API clients with per-instance credentials |
| Writing pure validation rules or policy checks | Building stateful domain models, parsers, or builders |

!!! tip "Keep It Simple"
    In Orbita, 90% of your web application (routes, models, services, policies, CLI commands) will be cleanest as plain TypeLua modules. Reach for `ob.class()` when multiple stateful instances genuinely make the design clearer.

---

**Previous:** [← Type System](type-system.md) · **Next:** [Error Handling →](error-handling.md)
