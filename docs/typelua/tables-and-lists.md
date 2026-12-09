# Tables & Lists

The **table** (`{ ... }`) is TypeLua's universal data structure. It serves as both **lists (arrays)** and **maps (dictionaries / structs)**.

---

## Lists (1-Indexed Arrays)

Lists are tables with sequential integer keys starting at **`1`**:

```lua
local fruits: { string } = { "apple", "banana", "cherry" }

print(fruits[1])   -- "apple"
print(#fruits)     -- 3 (length operator)

table.insert(fruits, "mango")  -- append to end
table.remove(fruits, 2)        -- remove "banana"
```

Iterating over a list with `ipairs` (or generalized iteration):

```lua
for i, fruit in ipairs(fruits) do
    print(`#{i}: {fruit}`)
end
```

---

## Maps & Structs (Key-Value Tables)

```lua
local user = {
    id = 1,
    name = "Ada Lovelace",
    role = "admin",
}

-- Dot notation and bracket notation are equivalent:
print(user.name)      -- "Ada Lovelace"
print(user["role"])   -- "admin"

-- Update or add keys:
user.active = true
user.role = nil       -- removes the key
```

Iterating over a map with `pairs`:

```lua
for key, value in pairs(user) do
    print(key, "=", value)
end
```

---

## Nested Structures & JSON

Tables serialize directly to JSON via `ob:json` (and are returned directly by `ob:db` queries and `ctx:json(...)`):

```lua
local json = require("ob:json")

local response = {
    ok = true,
    items = {
        { id = 1, title = "Write docs" },
        { id = 2, title = "Ship v0.5" },
    },
}

print(json.encode_pretty(response))
```

---

## Useful `table` Helpers

| Function | Example | Description |
| :--- | :--- | :--- |
| `#t` | `#fruits` | Number of sequential elements in a list |
| `table.insert(t, v)` | `table.insert(list, "x")` | Appends `v` to the end of `t` |
| `table.remove(t, i?)` | `table.remove(list, 1)` | Removes and returns element at `i` (default: last) |
| `table.concat(t, sep)` | `table.concat(tags, ", ")` | Joins a list of strings with a separator |
| `table.sort(t, cmp?)` | `table.sort(nums)` | Sorts a list in-place |
| `table.find(t, val)` | `table.find(roles, "admin")` | Returns index of `val` or `nil` |

---

**Previous:** [← Basic Types & Operators](basic-types.md) · **Next:** [Control Flow →](control-flow.md)
