# Functions & Modules

Functions are first-class values in TypeLua, supporting optional type annotations, closures, and **multiple return values** (used throughout Orbita's standard library for `(result, err)` patterns).

---

## Defining Functions

```lua
local function add(a: number, b: number): number
    return a + b
end

-- Anonymous function / closure
local function make_multiplier(factor: number)
    return function(x: number): number
        return x * factor
    end
end

local double = make_multiplier(2)
print(double(21)) -- 42
```

### Multiple Return Values

```lua
local function divide(a: number, b: number): (number?, string?)
    if b == 0 then
        return nil, "cannot divide by zero"
    end
    return a / b, nil
end

local value, err = divide(10, 2)
if err then
    print("Error:", err)
else
    print("Result:", value) -- 5
end
```

---

## Method Call Syntax (`:`)

Calling `obj:method(arg)` is syntactic sugar for `obj.method(obj, arg)` — passing `self` automatically as the first argument. You will see this everywhere in `ob:router` (`ctx:json(...)`) and `ob:db` (`Tasks:find(id)`):

```lua
local counter = { value = 0 }

function counter:increment(step: number)
    self.value += step
end

counter:increment(5)
print(counter.value) -- 5
```

---

## Modules & `require()`

Every `.tyl` or `.lua` file is a module that returns a table (or a single value/function) at the end:

**`src/utils/slug.tyl`**

```lua
local M = {}

function M.slugify(text: string): string
    return string.lower(text):gsub("[^a-z0-9]+", "-"):gsub("^-+", ""):gsub("-+$", "")
end

return M
```

**`src/main.tyl`**

```lua
local slug = require("./utils/slug")
local json = require("ob:json") -- built-in Rust stdlib

print(slug.slugify("Hello TypeLua!")) -- "hello-typelua"
```

Orbita resolves `require(...)` automatically in this order:
1. Built-in `ob:*` modules (`ob:http`, `ob:router`, `ob:db`, `ob:cache`, `ob:auth`, ...)
2. Relative project files (`./...`, `../...`, automatically checking `.tyl`, `.lua`, `.luax`, `init.tyl`)
3. Installed Git packages in `.ob/packages/`

---

**Previous:** [← Control Flow](control-flow.md) · **Next:** [Type System →](type-system.md)
