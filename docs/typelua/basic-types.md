# Basic Types & Operators

Just like Elixir's *Basic Types* guide, let's start with the core building blocks of TypeLua: numbers, booleans, strings, `nil`, variables, and operators.

---

## Primitive Types

TypeLua has four core primitive types:

| Type | Examples | Notes |
| :--- | :--- | :--- |
| `number` | `42`, `3.14`, `-10`, `1_000_000` | 64-bit IEEE-754 floating point (supports `_` separators) |
| `string` | `"hello"`, `'orbita'`, `` `Hi {name}` `` | Immutable UTF-8 byte strings |
| `boolean` | `true`, `false` | Only `false` and `nil` are falsy (`0` and `""` are truthy!) |
| `nil` | `nil` | Represents absence of a value |

---

## Variables (`local`)

Always declare variables with `local` (lexically scoped). Type annotations are optional:

```lua
local count: number = 10
local price = 19.90
local active: boolean = true
local title: string = "Orbita"
local nothing: string? = nil
```

---

## String Interpolation & Concatenation

Concatenate strings with `..`, or use **backtick string interpolation**:

```lua
local user = "Ada"
local tasks = 3

local a = "Hello, " .. user .. "!"
local b = `Hello, {user}! You have {tasks} pending tasks.`
```

Common string helpers:

```lua
#title                  -- length (6)
string.upper("orbita")  -- "ORBITA"
string.lower("ORBITA")  -- "orbita"
string.sub("orbita", 1, 3) -- "orb" (1-indexed!)
tostring(42)            -- "42"
tonumber("42")          -- 42
```

---

## Operators

### Arithmetic

```lua
local sum = 10 + 5      -- 15
local diff = 10 - 5     -- 5
local prod = 10 * 5     -- 50
local quot = 10 / 4     -- 2.5
local floor_div = 10 // 4 -- 2
local rem = 10 % 3      -- 1
local pow = 2 ^ 8       -- 256
```

### Comparison & Logic

Notice that **"not equal"** in TypeLua is `~=` (not `!=`), and logical operators are English words (`and`, `or`, `not`):

```lua
10 == 10    -- true
10 ~= 20    -- true
5 < 10      -- true
5 >= 5      -- true

true and false  -- false
true or false   -- true
not true        -- false

-- Idiomatic default values with `or`:
local port = custom_port or 3000
```

> **Watch out for truthiness:** In TypeLua/Lua, **`0` and `""` are truthy**. Only `false` and `nil` evaluate to false in conditions.

---

**Previous:** [← Introduction](index.md) · **Next:** [Tables & Lists →](tables-and-lists.md)
