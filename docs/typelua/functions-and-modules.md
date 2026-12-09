# Functions & Modules

## Introduction

Functions are **first-class values** in TypeLua: you can store them in variables, pass them into middlewares (`app:use(fn)`), return them from factories, and capture outer variables as closures. Paired with Orbita's module loader and `@src/` path aliases, functions and modules form the backbone of every clean Orbita codebase.

---

## Defining Functions

Always declare file-local helper functions with `local function`:

```lua
local function format_currency(cents: number, symbol: string?): string
    local prefix = symbol or "$"
    return string.format("%s%.2f", prefix, cents / 100)
end

print(format_currency(1995))       --> "$19.95"
print(format_currency(4990, "R$")) --> "R$49.90"
```

### Optional & Default Parameters
Parameters omitted by the caller arrive as `nil`. Mark optional parameters with `?` in the type annotation and provide defaults cleanly:

```lua
local function paginate(page: number?, per_page: number?): (number, number)
    local p = math.max(1, page or 1)
    local limit = math.clamp(per_page or 20, 1, 100)
    local offset = (p - 1) * limit
    return limit, offset
end
```

---

## Multiple Return Values

Unlike JavaScript or Python (where returning multiple values requires allocating a temporary object or tuple), TypeLua natively supports **zero-allocation multiple return values**!

This is why Orbita's APIs (`ctx:validate()`, `auth.jwt_verify()`, service layers) use `(value, err)` tuples everywhere:

```lua
local function divide(a: number, b: number): (number?, string?)
    if b == 0 then
        return nil, "division by zero"
    end
    return a / b, nil
end

local result, err = divide(10, 2)
if err then
    print("Failed:", err)
else
    print("Result:", result) --> 5
end
```

### Ignoring Unneeded Return Values
By convention, use `_` to discard return values you don't need:

```lua
local _, err = divide(10, 0)
```

---

## Variadic Functions (`...`)

Functions can accept a variable number of arguments with `...`:

```lua
local function sum(...: number): number
    local total = 0
    for _, n in ipairs({ ... }) do
        total += n
    end
    return total
end

print(sum(10, 20, 30, 40)) --> 100
```

---

## Closures & Higher-Order Functions

A function defined inside another function captures its surrounding `local` variables automatically — the exact pattern used for Orbita middlewares and route factories:

```lua
-- Middleware factory that captures `required_role` in a closure
local function require_role(required_role: string)
    return function(ctx, next)
        if not ctx.user or ctx.user.role ~= required_role then
            return ctx:json({ error = `Requires role '{required_role}'` }, 403)
        end
        return next()
    end
end

app:use(require_role("admin"))
```

---

## Method Syntax: `.` vs `:`

One of the most important syntax idioms in TypeLua is the difference between a **dot call** (`obj.fn(obj, x)`) and a **colon call** (`obj:fn(x)`):

- `obj:method(arg)` is syntactic sugar for `obj.method(obj, arg)` — it passes `obj` automatically as the implicit first parameter (`self`).
- Use **dot (`.`)** for stateless module functions (`cache.get("key")`, `json.encode(tbl)`, `math.floor(x)`).
- Use **colon (`:`)** for stateful instances (`ctx:json(data)`, `Issues:find(1)`, `conn:transaction(fn)`).

```lua
local Counter = {}
Counter.__index = Counter

function Counter.new(start: number?)
    return setmetatable({ value = start or 0 }, Counter)
end

-- Colon definition gives implicit `self`
function Counter:increment(step: number?)
    self.value += (step or 1)
    return self.value
end

local c = Counter.new(10)
print(c:increment(5)) --> 15
```

---

## Modules & `require()`

Every `.tyl` file in Orbita is a self-contained **module**. It executes once on its first `require()`, caches its returned value in memory, and returns that same value on subsequent `require()` calls.

### Exporting a Module Table

```lua
-- src/apps/issues/service.tyl
local Issues = require("@issues/model")
local cache  = require("ob:cache")

local IssueService = {}

-- Private helper (not attached to IssueService)
local function normalize_title(raw: string): string
    return raw:gsub("^%s+", ""):gsub("%s+$", "")
end

-- Public API
function IssueService.create(author_id: number, title: string, priority: string)
    local clean = normalize_title(title)
    local issue = Issues:create({
        author_id = author_id,
        title     = clean,
        priority  = priority,
    })
    cache.delete_prefix("issues:list:")
    return issue
end

return IssueService
```

### Built-in Modules (`ob:*`) vs. Relative vs. Path Aliases

Orbita supports four clean import styles:

```lua
-- 1. Built-in Orbita standard library
local db     = require("ob:db")
local cache  = require("ob:cache")

-- 2. Built-in `@src/` alias (always resolves to your project's `src/` folder)
local app    = require("@src/app")

-- 3. Custom aliases defined in `ob.toml` under `[paths]`
local Users  = require("@auth/model")
local Issues = require("@issues/service")

-- 4. Relative imports (for files in the same folder)
local rules  = require("./rules")
```

Configure custom feature aliases in `ob.toml` so you never write fragile `require("../../../auth/model")` paths:

```toml
# ob.toml
[paths]
"@auth"   = "src/apps/auth"
"@issues" = "src/apps/issues"
"@shared" = "src/shared"
```

---

**Previous:** [← Control Flow](control-flow.md) · **Next:** [Type System →](type-system.md)
