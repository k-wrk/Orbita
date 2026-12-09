# Basic Types & Operators

## Introduction

TypeLua has a remarkably small, clean set of primitive types: **`number`**, **`string`**, **`boolean`**, and **`nil`** — plus **`table`** (covered in the next chapter) and **`function`**. Because there are no separate `int32`/`int64`/`float32`/`float64` hierarchies or `null` vs `undefined` confusion, everyday code stays concise and predictable.

You can inspect the runtime type of any value at any time using the built-in `typeof(value)` (or standard `type(value)`) function:

```lua
print(typeof(42))        --> "number"
print(typeof("orbita"))  --> "string"
print(typeof(true))      --> "boolean"
print(typeof(nil))       --> "nil"
```

---

## Numbers (`number`)

All numbers in TypeLua are IEEE-754 64-bit double-precision floating-point values (`number`), which accurately represent integers up to $2^{53}$ ($9{,}007{,}199{,}254{,}740{,}992$) as well as decimals.

### Numeric Literals
TypeLua supports readable numeric underscores, hexadecimal, and binary literals:

```lua
local count: number     = 1_000_000   -- underscores improve readability
local price: number     = 49.90
local hex_color: number = 0x2563EB
local mask: number      = 0b1010_0101
local scientific: number = 1.5e6      -- 1500000
```

### Arithmetic & Compound Assignment Operators
All standard math operators are supported, along with modern compound assignments (`+=`, `-=`, `*=`, `/=`, `//=`, `%=`, `^=`):

```lua
local a = 10
local b = 3

print(a + b)   --> 13     (addition)
print(a - b)   --> 7      (subtraction)
print(a * b)   --> 30     (multiplication)
print(a / b)   --> 3.3333 (float division)
print(a // b)  --> 3      (floor / integer division)
print(a % b)   --> 1      (modulo / remainder)
print(2 ^ 8)   --> 256    (exponentiation)

-- Compound assignments
local total = 100
total += 25    -- 125
total -= 5     -- 120
total *= 2     -- 240
```

### The `math` Library
Common math utilities live in the built-in `math` table:

```lua
math.floor(3.9)          --> 3
math.ceil(3.1)           --> 4
math.round(3.5)          --> 4
math.abs(-42)            --> 42
math.min(10, 4, 8)       --> 4
math.max(10, 4, 8)       --> 10
math.clamp(150, 0, 100)  --> 100
```

---

## Strings & Interpolation (`string`)

Strings in TypeLua are immutable sequences of UTF-8 bytes. You can write them with single quotes (`'...'`), double quotes (`"..."`), multi-line brackets (`[[...]]`), or **backtick interpolated strings** (`` `...` ``).

### String Interpolation (Backticks)
Backtick strings embed any TypeLua expression inside `{...}` — cleanly replacing verbose `..` chains:

```lua
local user = "Ada"
local open_issues = 4

local banner = `Welcome back, {user}! You have {open_issues} open {if open_issues == 1 then "issue" else "issues"}.`
print(banner)
--> "Welcome back, Ada! You have 4 open issues."
```

### Concatenation & Length
- Use `..` (or `..=`) to concatenate strings.
- Use the `#` prefix operator to get a string's byte length.

```lua
local greeting = "Hello"
greeting ..= ", Orbita!"
print(greeting)  --> "Hello, Orbita!"
print(#greeting) --> 14
```

### Multi-Line Strings (`[[ ... ]]`)
Long SQL queries, HTML snippets, or email bodies are clean and escape-free inside double brackets `[[ ... ]]`:

```lua
local sql = [[
    SELECT issues.id, issues.title, users.name AS author
    FROM issues
    LEFT JOIN users ON users.id = issues.author_id
    WHERE issues.status = ?
    ORDER BY issues.id DESC
]]
```

### Essential `string` Methods
Strings can be called with either `string.method(s, ...)` or colon syntax `s:method(...)`:

```lua
local s = "  Orbita Framework  "

s:lower()                  --> "  orbita framework  "
s:upper()                  --> "  ORBITA FRAMEWORK  "
s:sub(3, 8)                --> "Orbita" (1-based inclusive!)
string.split("a,b,c", ",") --> { "a", "b", "c" }
s:find("Frame")            --> 10, 14 (start, end indices)
s:gsub("Framework", "Web") --> "  Orbita Web  "
string.format("ID #%04d", 7) --> "ID #0007"
```

---

## Booleans, `nil`, and Truthiness

TypeLua has only **two falsy values**: `false` and `nil`. **Everything else is truthy** — including `0`, `""` (empty string), and `{}` (empty table)!

```lua
if 0 then
    print("0 is TRUTHY in TypeLua!") -- runs!
end

if "" then
    print("Empty string is TRUTHY!") -- runs!
end

-- Always check string length or numeric equality explicitly:
local title = ""
if #title == 0 then
    print("Title is empty")
end
```

!!! warning "Common Gotcha for JS / Python / PHP Developers"
    Never write `if not input then` expecting to catch an empty string `""`! Write `if not input or #input == 0 then` instead.

### Logical Operators & Short-Circuit Defaults
TypeLua's `and`, `or`, and `not` return their operand values (not just booleans), making default-value expressions super idiomatic:

```lua
-- Default fallback when a value is nil
local port = tonumber(os.getenv("PORT")) or 3000
local host = config_host or "127.0.0.1"

-- Safe nil guard with `and`
local email = user and user.email or "guest@orbita.local"
```

!!! tip "When Defaulting a Boolean, Prefer `if`-Expressions"
    Because `false or true` evaluates to `true`, don't use `or` to default an optional boolean that could legitimately be `false`. Use `if opts.enabled ~= nil then opts.enabled else true`.

---

## Comparison Operators

| Operator | Meaning | Example |
| :--- | :--- | :--- |
| `==` | Strict equality (no type coercion!) | `1 == "1"` is **`false`** |
| `~=` | Strict inequality | `"open" ~= "closed"` is **`true`** |
| `<`, `<=`, `>`, `>=` | Ordering (numbers or lexicographic strings) | `10 > 3` is **`true`** |

Unlike JavaScript's `==` or PHP's `==`, TypeLua **never performs implicit type coercion** during equality checks:

```lua
print(1 == "1")   --> false
print(0 == false) --> false
print(nil == false) --> false
```

Convert explicitly with `tonumber(s)` or `tostring(v)` when parsing route parameters (`ctx.params.id`) or query strings (`ctx.query.page`):

```lua
local id = tonumber(ctx.params.id)
if not id then
    return ctx:json({ error = "Invalid numeric ID" }, 400)
end
```

---

**Previous:** [← Introduction](index.md) · **Next:** [Tables & Lists →](tables-and-lists.md)
