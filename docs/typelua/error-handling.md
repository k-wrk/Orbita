# Error Handling

TypeLua uses two complementary error-handling patterns: **explicit `(value, err)` tuples** for expected failures (validation, auth, parsing) and **`error()` / `pcall()`** for unexpected exceptions.

---

## 1. Idiomatic `(value, err)` Pattern

Across Orbita's standard library (`ctx:validate`, `auth.jwt_verify`, etc.), recoverable errors return `nil, err`:

```lua
local auth = require("ob:auth")

local payload, err = auth.jwt_verify(token)
if err then
    return ctx:json({ error = err }, 401)
end

return ctx:json({ user_id = payload.sub })
```

Writing your own helpers in the same style keeps control flow explicit and predictable:

```lua
local function parse_positive(raw: string): (number?, string?)
    local n = tonumber(raw)
    if not n or n <= 0 then
        return nil, "must be a positive number"
    end
    return n, nil
end
```

---

## 2. `error()` and `pcall()`

Use `error("message")` to abort immediately (for example, inside `db:transaction(...)` to trigger an automatic rollback), and `pcall(fn, ...)` to catch errors safely:

```lua
local ok, result = pcall(function()
    local fs = require("ob:fs")
    return fs.read_file("missing.txt")
end)

if not ok then
    print("Caught error:", result)
end
```

### Automatic Transaction Rollback

In `ob:db`, any `error()` thrown inside `conn:transaction(...)` automatically executes `ROLLBACK`:

```lua
conn:transaction(function()
    Orders:create({ total = 99 })
    if not charge_card() then
        error("payment declined") -- rolls back the order!
    end
end)
```

### Automatic 500 Handling in `ob:router`

Any unhandled error in a route handler is caught by `ob:router` and rendered through your `_error.html` template. When `APP_ENV=production`, internal stack traces are hidden automatically.

---

**Previous:** [← Classes & OOP (`ob.class`)](classes.md) · **Next:** [Fullstack Web Overview →](../fullstack/index.md)
