# Tables & Lists

## Introduction

In TypeLua, the **`table`** is the single, unified data structure powering arrays/lists, dictionaries/maps, structs/records, modules, and objects. Because tables are deeply optimized inside the VM (with separate internal array and hash parts), they are both fast and remarkably versatile.

Understanding how to use tables idiomatically — lists, maps, iteration, cloning, and immutability — is the single biggest lever for writing clean Orbita applications.

---

## Lists (1-Based Arrays)

A list is a table with sequential integer keys starting at **`1`**:

```lua
local languages: { string } = { "TypeLua", "Rust", "SQL" }

print(languages[1])  --> "TypeLua"  (first element is index 1!)
print(languages[2])  --> "Rust"
print(#languages)    --> 3          (length operator)
```

!!! warning "1-Based Indexing"
    `languages[0]` is `nil`! The first item is always `languages[1]`, and the last item is `languages[#languages]`.

### Mutating Lists (`table.*`)
The standard `table` library provides fast, built-in operations for lists:

```lua
local tags = { "web", "api" }

-- Append to the end
table.insert(tags, "cli")              --> { "web", "api", "cli" }

-- Insert at a specific position
table.insert(tags, 1, "typelua")       --> { "typelua", "web", "api", "cli" }

-- Remove from the end (returns removed value)
local last = table.remove(tags)        --> "cli"

-- Check membership
local idx = table.find(tags, "api")    --> 3 (or nil if not found)

-- Sort in place (optional comparator function)
table.sort(tags)                       --> { "api", "typelua", "web" }

-- Join into a single string
print(table.concat(tags, ", "))        --> "api, typelua, web"
```

---

## Maps & Records (Dictionaries)

A map associates string (or any non-`nil`) keys with values. Both dot notation (`user.name`) and bracket notation (`user["name"]`) access the same key:

```lua
local user = {
    id     = 42,
    name   = "Ada Lovelace",
    role   = "admin",
    active = true,
}

print(user.name)      --> "Ada Lovelace"
print(user["role"])   --> "admin"

-- Update or add a key
user.email = "ada@orbita.dev"

-- Delete a key by assigning nil
user.active = nil
```

### Keys with Hyphens, Spaces, or Dynamic Names
Use square brackets `[...]` when a key isn't a valid identifier (such as HTTP headers) or comes from a variable:

```lua
local headers = {
    ["Content-Type"] = "application/json",
    ["X-Request-Id"] = req_id,
}

local field = "role"
print(user[field]) --> "admin"
```

!!! note "Length (`#`) Only Counts Sequential List Items"
    The `#` operator returns the length of a **list** (`#{ "a", "b", "c" } == 3`). On a dictionary/map (`#{ a = 1, b = 2 }`), `#` returns `0`! To count keys in a map, iterate with `pairs`.

---

## Iterating Over Tables

TypeLua gives you three clean ways to iterate:

### 1. Generalized Iteration (Recommended)
TypeLua supports direct `for k, v in tbl` iteration without wrapping in `pairs()` or `ipairs()`:

```lua
-- Iterating a list (in order: 1, 2, 3...)
for index, lang in languages do
    print(`{index}. {lang}`)
end

-- Iterating a map (key, value)
for key, value in headers do
    print(`{key}: {value}`)
end
```

### 2. Explicit `ipairs` (Lists) & `pairs` (Maps)
You will also frequently see standard Lua `ipairs` (guaranteed sequential `1..N` order) and `pairs` (all keys):

```lua
for i, issue in ipairs(issues) do
    print(`#{issue.id} — {issue.title}`)
end

for field, err_msg in pairs(validation_errors) do
    print(`Field '{field}' failed: {err_msg}`)
end
```

### 3. Numeric `for` Loops
When you need exact index ranges or reverse iteration:

```lua
-- Reverse iterate a list
for i = #languages, 1, -1 do
    print(languages[i])
end
```

---

## Reference Semantics & Cloning

Like objects in JavaScript or dicts in Python, **tables are passed and assigned by reference**:

```lua
local original = { status = "open", priority = "high" }
local alias = original
alias.status = "closed"

print(original.status) --> "closed" (both point to the same table!)
```

To make a shallow copy so mutations don't affect the original, use `table.clone(tbl)`:

```lua
local copy = table.clone(original)
copy.status = "archived"

print(original.status) --> "closed" (unchanged!)
print(copy.status)     --> "archived"
```

### Freezing Read-Only Constants (`table.freeze`)
For shared constants (like allowed status lists or permission maps), freeze the table so accidental runtime mutations fail immediately:

```lua
local PRIORITIES = table.freeze({ "low", "medium", "high", "urgent" })
```

---

## Common Functional Patterns

Building small reusable helpers for filtering, mapping, and grouping keeps your route handlers and services declarative and easy to read:

```lua
local function filter<T>(list: { T }, predicate: (T) -> boolean): { T }
    local out: { T } = {}
    for _, item in ipairs(list) do
        if predicate(item) then
            table.insert(out, item)
        end
    end
    return out
end

local function map<T, U>(list: { T }, transform: (T) -> U): { U }
    local out: { U } = {}
    for _, item in ipairs(list) do
        table.insert(out, transform(item))
    end
    return out
end

-- Example usage on database rows:
local urgent_titles = map(
    filter(issues, function(i) return i.priority == "urgent" end),
    function(i) return i.title end
)
```

---

## Empty Tables & JSON Serialization (`ob:json`)

Because Lua uses `{}` for both empty lists and empty maps, `ob:json` serializes a table with sequential keys `1..N` as a JSON array `[...]` and a table with string keys as a JSON object `{...}`:

```lua
local json = require("ob:json")

json.encode({ "a", "b" })           --> '["a","b"]'
json.encode({ ok = true, id = 7 })  --> '{"id":7,"ok":true}'
```

---

**Previous:** [← Basic Types & Operators](basic-types.md) · **Next:** [Control Flow →](control-flow.md)
