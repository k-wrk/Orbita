# Error Handling

## Introduction

Good error handling separates **expected domain failures** (invalid user input, record not found, insufficient stock, expired JWT) from **unexpected runtime bugs** (indexing `nil`, database connection lost, invalid SQL).

TypeLua gives you two clean mechanisms — and knowing when to use each makes your Orbita applications rock-solid and effortless to debug.

---

## Pattern 1: `(value, err)` Return Tuples (Recommended for Expected Errors)

Just like Go and Elixir, the idiomatic way to handle expected failures in TypeLua services is returning `(result, nil)` on success and `(nil, error_info)` on failure. There is no hidden control flow and no exception overhead:

```lua
-- src/apps/orders/service.tyl
local Products = require("@products/model")
local Orders   = require("@orders/model")

local OrderService = {}

function OrderService.place(user_id: number, product_id: number, qty: number)
    if qty <= 0 then
        return nil, { status = 422, message = "Quantity must be greater than zero" }
    end

    local product = Products:find(product_id)
    if not product then
        return nil, { status = 404, message = "Product not found" }
    end

    if product.stock < qty then
        return nil, { status = 409, message = "Insufficient stock" }
    end

    local order = Orders:create({
        user_id     = user_id,
        product_id  = product.id,
        quantity    = qty,
        total_cents = product.price_cents * qty,
    })
    return order, nil
end

return OrderService
```

In your route handler, handling the error is completely explicit:

```lua
app:post("/api/v1/orders", function(ctx)
    local order, err = OrderService.place(ctx.user.id, data.product_id, data.qty)
    if err then
        return ctx:json({ error = err.message }, err.status)
    end
    return ctx:json({ data = order }, 201)
end)
```

---

## Pattern 2: `error()`, `assert()`, and `pcall()`

For unexpected failures, invariant violations, or wrapping operations that can throw (like `json.decode`, `conn:transaction`, or external HTTP calls), TypeLua provides `error`, `assert`, and `pcall`.

### Raising Errors (`error` & `assert`)
- `error("message")` aborts the current execution immediately and unwinds the stack.
- `assert(condition, "message")` returns `condition` if truthy, or calls `error("message")` if `false`/`nil`.

```lua
local function require_positive(n: number): number
    assert(n > 0, `Expected a positive number, got {n}`)
    return n
end
```

### Catching Errors Safely with `pcall`
`pcall(fn, ...)` ("protected call") executes `fn` inside a safety boundary and returns `(ok, result_or_err)`:

```lua
local json = require("ob:json")

local ok, parsed = pcall(json.decode, raw_payload)
if not ok then
    return ctx:json({ error = "Malformed JSON body", detail = parsed }, 400)
end

-- `parsed` is guaranteed to be the decoded table here!
print(parsed.title)
```

### Transactions + `pcall`
Because `conn:transaction(fn)` rolls back automatically whenever `fn` raises an error, pairing `pcall` with `conn:transaction` gives you clean atomic rollbacks:

```lua
local ok, res = pcall(function()
    return conn:transaction(function()
        local product = assert(Products:find(product_id), "Product not found")
        assert(product.stock >= qty, "Insufficient stock")
        Products:update(product.id, { stock = product.stock - qty })
        return Orders:create({ product_id = product.id, quantity = qty })
    end)
end)

if not ok then
    return ctx:json({ error = tostring(res) }, 409)
end
```

---

## How Orbita Formats Uncaught Errors

When an uncaught error escapes a script, CLI command, or HTTP route handler, Orbita gives you best-in-class diagnostics automatically:

- **In the Terminal (Rust `rustc`-style)**:
  Orbita prints a colored error header (`error[DatabaseError]: ...`), points to the exact file and line (`--> src/apps/issues/routes/issues/[id].tyl:12`), renders the surrounding source snippet with `^^^` carets on the failing line, and displays a clean application stack trace.
- **In the Browser (Laravel Ignition–style, when `APP_ENV != "production"`)**:
  Orbita renders the interactive **Orbita Error Debugger** with clickable stack frames, a highlighted ±6-line source code viewer, and full Request Context (`Method`, `Path`, `Query`, `Route Params`).
- **In Production (`APP_ENV=production`)**:
  Orbita logs the full diagnostic privately to `stderr` and returns a clean `500 Internal Server Error` (or your custom `_error.html`) to the client without ever leaking source code or stack traces.

---

## Summary Cheat Sheet

| Situation | Recommended Pattern |
| :--- | :--- |
| Form / API validation failure | `local data, errs = ctx:validate(rules)` |
| Business rule / 404 / 409 conflict | Return `nil, { status = ..., message = ... }` |
| Parsing untrusted JSON / third-party I/O | `local ok, res = pcall(json.decode, body)` |
| Atomic multi-table DB rollback | `conn:transaction(function() ... error(...) end)` |
| Internal bug / impossible state | `assert(cond, "clear invariant message")` |

---

**Previous:** [← Classes & OOP (`ob.class`)](classes.md) · **Next:** [Explore `ob:*` Standard Library →](../stdlib/overview.md)
