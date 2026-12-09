# Type System

## Introduction

TypeLua uses **gradual static typing**: you can start writing plain, untyped Lua when prototyping and progressively add rich type annotations — `type` aliases, optional types (`T?`), union types (`"open" | "closed"`), intersections, and generics (`<T>`) — as your codebase grows.

Types give you instant autocomplete, refactoring safety, and bug detection in your editor via **`ob lsp`** (and the Orbita VS Code / Antigravity extension), while adding **zero runtime overhead** when executed by Orbita's JIT VM.

---

## Primitive & Variable Annotations

Attach a type to any `local` variable, function parameter, or return value using `: Type`:

```lua
local title: string = "Fix login redirect"
local retries: number = 3
local is_admin: boolean = false
local notes: { string } = { "first", "second" }
```

For simple assignments where the type is obvious (`local count = 0`), TypeLua infers the type automatically — you only need explicit annotations on function signatures, exported contracts, and complex tables.

---

## Optional Types (`T?`)

Append `?` to any type to allow `nil` (shorthand for `T | nil`):

```lua
local function find_nickname(user: { name: string, nickname: string? }): string
    if user.nickname then
        -- Inside this branch, TypeLua narrows `user.nickname` from `string?` to `string`!
        return user.nickname:upper()
    end
    return user.name
end
```

---

## Defining Custom Types (`type` & `export type`)

Use `type` to describe domain models, DTOs, and service payloads. Prefix with `export type` so other modules can import and reuse your types:

```lua
-- src/apps/issues/types.tyl
export type Priority = "low" | "medium" | "high" | "urgent"
export type Status   = "open" | "in_progress" | "closed"

export type Issue = {
    id: number,
    title: string,
    description: string,
    priority: Priority,
    status: Status,
    author_id: number,
    created_at: string,
}

export type CreateIssueInput = {
    title: string,
    description: string?,
    priority: Priority?,
}
```

Now your service signatures become self-documenting:

```lua
local function create_issue(author_id: number, input: CreateIssueInput): Issue
    return Issues:create({
        author_id   = author_id,
        title       = input.title,
        description = input.description or "",
        priority    = input.priority or "medium",
        status      = "open",
    })
end
```

---

## Table Types: Arrays, Maps & Records

TypeLua distinguishes three clean table type shapes:

```lua
-- 1. Array / List (sequential 1..N)
type TagList = { string }

-- 2. Dictionary / Map (arbitrary keys of one type)
type HeaderMap = { [string]: string }
type ErrorBag  = { [string]: string }

-- 3. Record / Struct (fixed named fields)
type Pagination = {
    page: number,
    per_page: number,
    total: number,
    has_next: boolean,
}
```

---

## Union & Intersection Types

### Union Types (`A | B`)
A union represents a value that can be one of several types or exact string literals (great for discriminated state machines and API responses):

```lua
type ApiResult<T> =
    | { ok: true, data: T }
    | { ok: false, error: string, status: number }

local function handle(res: ApiResult<Issue>)
    if res.ok then
        -- Narrowed to `{ ok: true, data: Issue }`
        print("Loaded:", res.data.title)
    else
        -- Narrowed to `{ ok: false, error: string, status: number }`
        print(`HTTP {res.status}: {res.error}`)
    end
end
```

### Intersection Types (`A & B`)
Combine two table shapes into a single type — perfect for extending base records with joined fields:

```lua
type Timestamps = {
    created_at: string,
    updated_at: string?,
}

type IssueWithAuthor = Issue & Timestamps & {
    author_name: string,
}
```

---

## Function Types

Describe callback parameters and middleware signatures explicitly with `(Arg1, Arg2) -> ReturnType`:

```lua
type Predicate<T> = (item: T) -> boolean
type Middleware   = (ctx: any, next: () -> any) -> any

local function count_where<T>(items: { T }, check: Predicate<T>): number
    local n = 0
    for _, item in ipairs(items) do
        if check(item) then
            n += 1
        end
    end
    return n
end
```

---

## Generics (`<T>`)

Generics let you write reusable containers, repositories, and response wrappers without losing type safety:

```lua
export type Page<T> = {
    items: { T },
    page: number,
    total: number,
}

local function empty_page<T>(page: number): Page<T>
    return {
        items = {},
        page  = page,
        total = 0,
    }
end
```

---

## Type Assertions (`::`)

When you know more about a dynamic value (such as decoded JSON from `json.decode` or a raw SQL row) than the checker can infer, use the `::` cast operator:

```lua
local json = require("ob:json")
local payload = json.decode(raw_body) :: CreateIssueInput
```

!!! tip "Validate Untrusted Input at Runtime"
    Remember: `::` is a **compile/editor-time assertion**, not a runtime check! For untrusted HTTP requests, always validate at runtime with `ctx:validate(rules)` first.

---

**Previous:** [← Functions & Modules](functions-and-modules.md) · **Next:** [Classes & OOP (`ob.class`) →](classes.md)
