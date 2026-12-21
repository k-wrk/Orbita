# Caching (`ob:cache`)

## Introduction

Some data retrieval or computation tasks — like aggregating dashboard metrics, rendering a homepage feed, or calling a third-party API — are expensive to run on every single HTTP request. **Orbita's `ob:cache` module** gives you a unified, high-performance caching API backed by three interchangeable drivers:

- **`memory`** (default): Lock-free in-process RAM cache with LRU eviction and TTL expiration — zero network latency, ideal for single-node apps and hot lookups.
- **`sqlite`** *(persistent WAL)*: Disk-backed SQLite WAL cache shared across **all** multi-worker processes (`workers = 4`) and persisted across restarts — zero Redis required!
- **`redis`**: Distributed Redis / Valkey cache for horizontally scaled multi-server clusters.

Your application code calls the exact same `cache.remember(...)`, `cache.get(...)`, and `cache.delete_prefix(...)` functions regardless of which driver is active.

---

## Orbita's 3-Layer Cache Architecture

Performance in Orbita isn't just an application-level key-value store. Orbita automatically accelerates your app across three complementary layers:

1. **Layer 1 — Compiled `.html` Template Cache (Automatic, RAM)**:
   The first time a `.html` template is rendered, Orbita parses `@if`, `@for`, `{{ }}`, and `<slot />` into an optimized internal representation and caches it in memory. Every subsequent request skips parsing completely (in `--watch` mode, edits invalidate the entry automatically).
2. **Layer 2 — HTTP Asset ETag & `304 Not Modified` Cache (Automatic, Rust)**:
   Static files served via `app:static(...)` compute and cache content-based `ETag`s. Paired with `{{ asset('app.css') }}` (`?v=<hash>`), browsers receive `Cache-Control: public, max-age=31536000, immutable` or instant `304 Not Modified` responses without touching TypeLua.
3. **Layer 3 — Application Data Cache (`ob:cache`, Explicit)**:
   Your domain data — database queries, rendered fragments, API responses, and computed stats — cached with TTLs and prefix invalidation using `ob:cache`.

---

## Choosing & Switching Cache Drivers

Configure your preferred driver in `config.toml` or via the `CACHE_DRIVER` environment variable:

```toml
# config.toml
[cache]
# "memory" (default) | "sqlite" | "redis"
driver = "sqlite"
path   = "storage/cache.db"

# Applied when the app starts; `cache.use(...)` below overrides it from code.

# For multi-server clusters:
# driver = "redis"
# url    = "redis://127.0.0.1:6379/0"
```

You can also switch or inspect the active driver programmatically at startup:

```lua
local cache = require("ob:cache")

-- Switch to persistent SQLite WAL cache (shared across multi-worker processes)
cache.use("sqlite", { path = "storage/cache.db" })

-- Or switch to Redis
-- cache.use("redis", { url = os.getenv("REDIS_URL") })

print("Active cache driver:", cache.driver()) --> "sqlite"
```

### Which Driver Should I Choose?

| Driver | Latency | Shared Across Workers? | Persists Restarts? | Best For |
| :--- | :--- | :--- | :--- | :--- |
| **`memory`** | ~1 µs (RAM) | Per-process | No | Single-process apps, micro-caches (5–60s TTL), hot config. |
| **`sqlite`** | ~0.2 ms (WAL) | **Yes** (same machine) | **Yes** | Multi-worker (`workers = 4`) VPS deployments without Redis. |
| **`redis`** | ~0.5–1 ms (TCP) | **Yes** (multi-server) | Configurable | Horizontally scaled clusters behind a load balancer. |

---

## Core Cache Operations

### Retrieving & Storing Items

```lua
local cache = require("ob:cache")

-- Store a value (strings, numbers, booleans, or nested Lua tables) with a TTL in seconds
cache.set("stats:global", { open_issues = 12, users = 48 }, 60)

-- Retrieve it later (returns nil on miss or expiration)
local stats = cache.get("stats:global")

-- Check existence without decoding
if cache.has("stats:global") then
    print("Cache hit!")
end

-- Remove a single key
cache.delete("stats:global")

-- Clear the entire cache store
cache.clear()
```

---

## The Cache-Aside Pattern (`cache.remember`)

In real applications, you rarely want to write `if get() == nil then compute(); set() end` manually. **`cache.remember(key, ttl_seconds, callback)`** encapsulates the entire read-through pattern in one clean call:

1. Checks if `key` exists and is not expired.
2. On a **cache hit**, returns the cached value immediately without running `callback`.
3. On a **cache miss**, runs `callback()`, stores the returned value for `ttl_seconds`, and returns it.

```lua
-- src/apps/issues/service.tyl
local cache  = require("ob:cache")
local Issues = require("@issues/model")

local IssueService = {}

function IssueService.list_open(page: number)
    local key = "issues:list:open:p" .. tostring(page or 1)
    return cache.remember(key, 60, function()
        return Issues:select({ "issues.*", "users.name as author_name" })
            :left_join("users", "issues.author_id", "users.id")
            :where("issues.status", "=", "open")
            :order_by("issues.id", "desc")
            :limit(20)
            :offset(((page or 1) - 1) * 20)
            :all()
    end)
end

return IssueService
```

!!! tip "Structured Key Naming Conventions"
    Adopt a consistent colon-separated naming scheme like `issues:list:open:p1` and `issues:item:42`. That makes bulk invalidation effortless with `cache.delete_prefix("issues:list:")`.

---

## Cache Invalidation & Prefix Purging

There are two hard things in computer science: cache invalidation and naming things. Orbita makes invalidation straightforward with **`cache.delete(key)`** and **`cache.delete_prefix(prefix)`**.

Whenever your service mutates a record (`create`, `update`, `delete`), invalidate the affected cache keys immediately inside the service — not inside individual routes — so Web routes, REST APIs, and CLI commands all stay consistent:

```lua
function IssueService.create_issue(data)
    local issue = Issues:create(data)

    -- Invalidate all cached list pages and dashboard counters
    cache.delete_prefix("issues:list:")
    cache.delete("stats:global")

    return issue
end

function IssueService.update_issue(id: number, data)
    Issues:update(id, data)

    -- Invalidate the individual item AND all list pages
    cache.delete("issues:item:" .. tostring(id))
    cache.delete_prefix("issues:list:")
end
```

---

## Caching Dynamic Pages (`/issues/:id` & High-Traffic Portals)

A common question is how caching works for dynamic routes like `/products/:id` or `/posts/:slug` on high-traffic portals with hundreds of thousands of pages:

1. **Never cache per-user private pages globally** — if a page shows `ctx.user.name` or private admin controls, cache the **shared database query** (`cache.remember("product:" .. id, 300, ...)`), not the full HTML containing user session data.
2. **For public anonymous pages** (news articles, product catalogs, documentation), combine:
   - `cache.remember("page:article:" .. slug, 120, ...)` for the database payload, and
   - Short-TTL CDN / Nginx micro-caching (`Cache-Control: public, max-age=60, stale-while-revalidate=300`) at the edge.
3. **LRU Eviction protects your RAM**: The `memory` driver enforces a bounded capacity so bots crawling millions of random URLs can never cause an Out-Of-Memory crash.

---

## Inspecting Cache Metrics

You can inspect live cache hits, misses, and entry counts at any time via `cache.stats()` (or visually in the Dev Profiler at `/__orbita/debug`):

```lua
local st = cache.stats()
print(string.format(
    "Cache (%s): %d keys | %d hits | %d misses",
    cache.driver(), st.size or 0, st.hits or 0, st.misses or 0
))
```

---

## Bounding Memory (`cache.configure`)

The in-memory layer keeps at most `max_entries` keys and evicts the least recently used one when
it is full. Change the limit at startup if your working set is larger (or smaller):

```lua
local cache = require("ob:cache")
cache.configure({ max_entries = 50000 })   -- values below 1 are raised to 1
```

Lowering the limit evicts the oldest entries immediately.

