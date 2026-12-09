# Control Flow

TypeLua keeps control flow clean and readable — with both statement blocks (`if ... then ... end`) and **inline `if` expressions** (no cryptic `? :` needed).

---

## `if` / `elseif` / `else`

```lua
local score = 85

if score >= 90 then
    print("A")
elseif score >= 80 then
    print("B")
else
    print("C")
end
```

---

## Inline `if` Expressions

TypeLua supports `if ... then ... else ...` directly as an expression (similar to Elixir/Rust/Kotlin):

```lua
local label = if user.is_admin then "Admin" else "Member"

local badge_class =
    if priority == "high" then "badge-red"
    elseif priority == "medium" then "badge-amber"
    else "badge-green"
```

---

## Loops

### Numeric `for`

```lua
-- Inclusive from 1 to 5
for i = 1, 5 do
    print(i)
end

-- With a custom step (countdown)
for i = 10, 0, -2 do
    print(i)
end
```

### Iterating Lists & Maps

```lua
local tasks = { "Design", "Code", "Ship" }

for idx, task in ipairs(tasks) do
    print(idx, task)
end

local headers = { host = "localhost", accept = "application/json" }
for k, v in pairs(headers) do
    print(k, v)
end
```

### `while` and `repeat ... until`

```lua
local retries = 0
while retries < 3 do
    retries += 1
end
```

Use `break` to exit a loop early, and `continue` to skip to the next iteration:

```lua
for _, item in ipairs(items) do
    if item.archived then
        continue
    end
    process(item)
end
```

---

**Previous:** [← Tables & Lists](tables-and-lists.md) · **Next:** [Functions & Modules →](functions-and-modules.md)
