# Control Flow

## Introduction

TypeLua keeps control flow clean, explicit, and readable. Every block ends with `end` (no significant indentation pitfalls, no ambiguous dangling `else`), and modern additions like **`if ... then ... else` expressions** and **`continue`** eliminate the awkward workarounds of classic Lua.

---

## Conditional Statements (`if / elseif / else`)

Note that TypeLua uses `elseif` (one word) rather than `elif` or `else if`:

```lua
local function status_badge(status: string): string
    if status == "open" then
        return "badge-blue"
    elseif status == "in_progress" then
        return "badge-gold"
    elseif status == "closed" then
        return "badge-green"
    else
        return "badge-gray"
    end
end
```

### Guard Clauses (Early Returns)
In Orbita route handlers and services, prefer **flat guard clauses** over deeply nested `if` pyramids:

```lua
-- Clean, flat, easy to read from top to bottom
action = function(ctx)
    if not ctx.user then
        return ctx:redirect("/auth/login")
    end

    local data, errs = ctx:validate({ title = "required|min:3" })
    if errs then
        return { errors = errs, old = ctx:form() }
    end

    local issue = Issues:create({ title = data.title, author_id = ctx.user.id })
    return ctx:redirect(`/issues/{issue.id}`)
end
```

---

## Inline `if`-Expressions

TypeLua supports `if ... then ... else` directly inside any expression — much safer than `cond and a or b` (which breaks when `a` is `false` or `nil`):

```lua
local label = if count == 1 then "1 item" else `{count} items`

-- Multi-branch inline expressions work too!
local tier =
    if score >= 90 then "gold"
    elseif score >= 70 then "silver"
    else "bronze"
```

!!! tip "Always Prefer `if ... then ... else` Over `cond and a or b`"
    In classic Lua, `enabled and false or true` unexpectedly evaluates to `true`! TypeLua's `if enabled then false else true` always evaluates to the exact branch you expect.

---

## Dispatch Tables (Pattern-Matching / `switch` Idiom)

TypeLua doesn't need a `switch` statement with fallthrough bugs. For mapping keys to values or handlers, use a **lookup / dispatch table** — it's $O(1)$, concise, and easy to extend:

```lua
local PRIORITY_WEIGHTS: { [string]: number } = {
    urgent = 4,
    high   = 3,
    medium = 2,
    low    = 1,
}

local weight = PRIORITY_WEIGHTS[issue.priority] or 0
```

You can also dispatch functions by command or event name:

```lua
local handlers = {
    ["invoice.paid"] = function(payload)
        BillingService.mark_paid(payload.invoice_id)
    end,
    ["invoice.failed"] = function(payload)
        BillingService.notify_failure(payload.invoice_id)
    end,
}

local handler = handlers[event.type]
if handler then
    handler(event.data)
end
```

---

## Loops (`for`, `while`, `repeat`)

### Numeric `for` Loop
Runs from `start` to `stop` (**inclusive**) with an optional `step` (defaults to `1`):

```lua
for page = 1, 5 do
    print(`Loading page {page}`)
end

-- Step by 2
for n = 0, 10, 2 do
    print(n) --> 0, 2, 4, 6, 8, 10
end
```

### Generic `for` Loop
Iterates over tables, lists, or custom iterators:

```lua
for i, user in ipairs(users) do
    print(`{i}: {user.email}`)
end
```

### `while` Loop
Evaluates the condition **before** each iteration:

```lua
local retries = 0
while retries < 3 do
    local ok = try_connect()
    if ok then
        break
    end
    retries += 1
end
```

### `repeat ... until` Loop
Executes the body **at least once**, then checks the exit condition at the end (notice that variables declared inside the loop remain visible in the `until` clause):

```lua
local attempt = 0
repeat
    attempt += 1
    local response = fetch_next_page(attempt)
until response.done or attempt >= 10
```

---

## Skipping & Exiting with `continue` and `break`

- **`continue`** skips the rest of the current iteration and jumps straight to the next one.
- **`break`** exits the innermost loop immediately.

```lua
for _, issue in ipairs(issues) do
    if issue.status == "archived" then
        continue -- skip archived rows cleanly
    end

    if issue.priority == "urgent" then
        notify_on_call(issue)
        break -- stop after alerting on the first urgent outage
    end
end
```

---

**Previous:** [← Tables & Lists](tables-and-lists.md) · **Next:** [Functions & Modules →](functions-and-modules.md)
