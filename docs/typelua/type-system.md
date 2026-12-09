# Type System

TypeLua gives you **gradual static typing**: you can write plain untyped Lua when moving fast, and add type aliases, unions, optional types, and generics wherever you want clear contracts and editor tooling (`ob lsp`).

---

## Type Annotations & Optional Types (`?`)

```lua
local username: string = "ada"
local retries: number = 3
local nickname: string? = nil -- equivalent to `string | nil`
```

---

## Struct / Table Types (`type`)

Define reusable data shapes with `type` (or `export type` to share across modules):

```lua
export type Task = {
    id: number,
    title: string,
    priority: "low" | "medium" | "high",
    done: boolean,
    due_date: string?,
}

local function summarize(task: Task): string
    local mark = if task.done then "[x]" else "[ ]"
    return `{mark} {task.title} ({task.priority})`
end
```

---

## Union Types & Literal Types

Combine multiple allowed types or exact string literals with `|`:

```lua
type Priority = "low" | "medium" | "high"
type Id = number | string

local function format_id(id: Id): string
    if type(id) == "number" then
        return "#" .. tostring(id)
    end
    return id
end
```

---

## Array & Map Types

```lua
type StringList = { string }
type Headers = { [string]: string }

local tags: StringList = { "web", "typelua", "orbita" }
local hdrs: Headers = { ["Content-Type"] = "application/json" }
```

---

## Generics

Parameterize reusable types and helper functions with `<T>`:

```lua
type Page<T> = {
    items: { T },
    total: number,
    page: number,
}

local function first_or<T>(list: { T }, fallback: T): T
    if #list > 0 then
        return list[1]
    end
    return fallback
end
```

---

**Previous:** [← Functions & Modules](functions-and-modules.md) · **Next:** [Classes & OOP (`ob.class`) →](classes.md)
