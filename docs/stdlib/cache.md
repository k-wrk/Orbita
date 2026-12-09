# Caching (`ob:cache` & HTTP/Template Caching)

Orbita includes a **three-layer caching architecture** built directly in Rust with zero external dependencies:

1. **Compiled `.html` Template Cache** *(automatic)* — compiles each `.html` template into Luau once in memory, while keeping request data 100% dynamic.
2. **HTTP Asset Caching (`ETag` + `304` + `{{ asset(...) }}`)** *(automatic)* — Symfony AssetMapper-style content-hashed URLs, conditional `304 Not Modified` responses, and optimal `Cache-Control` headers.
3. **Application KV Cache (`ob:cache`)** — thread-safe in-memory key-value store with TTL, LRU eviction (`max_entries`), prefix invalidation, and `cache.remember(...)`.

---

## Layer 1: Compiled `.html` Template Cache

Every `.html` route template (`index.html`, `_layout.html`, components loaded via `html.template(...)`) is compiled from Orbita template syntax (`@if`, `@for`, `{{ }}`, `:attr`) into Luau source.

- **Production / single-file binary (`ob build --compile`)**: each `.html` template is compiled **once** and cached in memory. Subsequent requests skip disk I/O and HTML parsing completely, executing the compiled template directly with fresh per-request data.
- **Development (`ob run --watch`)**: Orbita checks each template file's `mtime` automatically and recompiles immediately whenever you save an `.html` file.

> **Important**: Template caching caches only the **compiled template logic**, never user-specific rendered HTML. Dynamic routes like `/products/:id` share a single compiled template entry in memory while rendering fresh data on every request.

---

## Layer 2: HTTP Asset Caching & `{{ asset(...) }}`

### Automatic `ETag`, `304 Not Modified`, and `Cache-Control`

When serving static files via `app:static("/public", "public")`, Orbita automatically:

- Computes and caches a content-based **`ETag`** (16-character SHA-256 hex digest).
- Checks the incoming **`If-None-Match`** header (supporting exact, weak `W/"..."`, multi-value, and `*` matches) and responds with **`304 Not Modified`** (empty body) when unchanged.
- Sets **`Cache-Control`** automatically:
  - In `--watch` dev mode: `no-cache` (always revalidates via `ETag`).
  - In production with a versioned `?v=<hash>` query string: `public, max-age=31536000, immutable`.
  - In production without `?v=`: `public, max-age=3600`.
- Handles **`HEAD`** requests without sending the file body.

### Cache-Busting with `{{ asset(...) }}`

Every `.html` template has access to the built-in `asset(path)` helper (also available in Lua as `html.asset(path)`):

```html
<head>
  <link rel="stylesheet" href="{{ asset('styles.css') }}" />
</head>
<body>
  <slot />
  <script src="{{ asset('app.js') }}"></script>
</body>
```

Orbita resolves `styles.css` against your mounted static directories (both filesystem and embedded binaries), hashes its contents, and outputs:

```html
<link rel="stylesheet" href="/public/styles.css?v=9f3a1c2d" />
```

Whenever `styles.css` changes, the `?v=` hash changes automatically, forcing browsers and CDNs to fetch the new version immediately while keeping immutable 1-year caching in production.

---

## Layer 3: Application Cache (`ob:cache`)

```lua
local cache = require("ob:cache")
```

`ob:cache` is a thread-safe in-memory key-value cache shared across all HTTP requests in the process. It supports strings, numbers, booleans, and nested Lua tables/arrays.

### `cache.remember(key, ttl_seconds, fn)`

The recommended Laravel/Rails-style pattern for caching database queries or expensive computations (e.g. dynamic routes like `/products/:id`):

```lua
local cache = require("ob:cache")
local Products = require("../../models/product")

return {
  load = function(ctx)
    local id = ctx.params.id
    local product = cache.remember("product:" .. id, 300, function()
      return Products:find(id)
    end)

    if not product then
      return ctx:not_found()
    end

    return { product = product }
  end
}
```

If `"product:42"` is present and not expired, `remember` returns the cached value without calling `fn`. Otherwise, it calls `fn()`, caches any non-`nil` result for `ttl_seconds` (pass `nil` or `0` for no expiration), and returns it.

### Invalidation

Invalidate a single entry when a record is updated, or an entire namespace with `delete_prefix`:

```lua
-- Single item invalidation
cache.delete("product:" .. id)

-- Invalidate all cached task lists for a user
local removed = cache.delete_prefix("tasks:user:" .. user_id .. ":")

-- Clear the entire application cache
cache.clear()
```

### API Reference

| Function | Signature | Description |
| :--- | :--- | :--- |
| `cache.get` | `(key: string) -> any \| nil` | Returns the cached value or `nil` if missing/expired. Updates LRU recency. |
| `cache.set` | `(key: string, value: any, ttl_seconds?: number) -> boolean` | Stores `value` with optional TTL in seconds (`nil`/`0` = no expiry). Setting `nil` deletes the key. |
| `cache.has` | `(key: string) -> boolean` | Checks whether a non-expired key exists. |
| `cache.delete` | `(key: string) -> boolean` | Removes a key. Returns `true` if it existed. |
| `cache.delete_prefix` | `(prefix: string) -> number` | Removes all keys starting with `prefix` and returns the number of removed keys. |
| `cache.clear` | `() -> nil` | Clears all entries from the application cache. |
| `cache.remember` | `(key: string, ttl_seconds: number \| nil, fn: () -> any) -> any` | Returns cached value or computes, caches, and returns `fn()`. |
| `cache.configure` | `({ max_entries?: number }) -> nil` | Sets the maximum number of cached entries (default `10000`). When full, expired keys are purged first and then least-recently-used (LRU) entries are evicted. |
| `cache.stats` | `() -> table` | Returns `{ size, max_entries, hits, misses, templates_cached, assets_cached }`. |

### Memory Protection (`max_entries`)

To prevent unbounded RAM growth on high-cardinality routes (such as `/products/:id` with thousands of items), `ob:cache` enforces a default limit of `10,000` entries with automatic expired-entry purging and LRU eviction. You can adjust this limit at startup:

```lua
local cache = require("ob:cache")
cache.configure({ max_entries = 50000 })
```

---

## Persistent & Distributed Drivers (`sqlite`, `redis`)

Switch `ob:cache` between in-memory, persistent **SQLite** (Rails 8 *Solid Cache* style), and **Redis/Valkey** without changing any application `get`/`set`/`remember` calls:

```lua
local cache = require("ob:cache")

-- Persistent SQLite cache (survives restarts, WAL mode)
cache.use("sqlite", { path = "storage/cache.db" })

-- Distributed Redis/Valkey cache (multi-server clusters)
cache.use("redis", { url = "redis://127.0.0.1/" })

-- Back to in-memory (default)
cache.use("memory")

print("Active driver:", cache.driver())
```

---

## Choosing a Cache Driver & Invalidation Patterns

| Driver | Best For | Persists Across Restarts? | Shared Across Servers? |
| :--- | :--- | :---: | :---: |
| `"memory"` *(default)* | Single-server apps, ultra-low latency (µs), hot data | No | No |
| `"sqlite"` *(Solid Cache)* | Single VPS with large datasets or persistent sessions | Yes | No |
| `"redis"` / `"valkey"` | Multi-server clusters behind a load balancer | Yes | Yes |

### Surgical vs Namespace Invalidation

When mutating a record (for example, publishing or editing a post), combine **single-key invalidation** with **prefix invalidation** for paginated lists:

```lua
-- After updating post #42:
cache.delete("post:42")           -- clears detail page cache immediately
cache.delete_prefix("posts:list:") -- clears all paginated/filtered list caches
```

### Working with CDNs & Nginx

- For **static assets** (`{{ asset('styles.css') }}`), Orbita emits `Cache-Control: public, max-age=31536000, immutable` — Cloudflare, Fastly, and Nginx cache them safely forever because the `?v=<hash8>` changes on every file edit.
- For **personalized HTML pages** (logged-in users), keep responses private and rely on **Layer 1** (compiled template cache) + **Layer 3** (`ob:cache` for DB queries).

**See also:** [Deploy with Nginx](../fullstack/deploy-nginx.md) · [Request Lifecycle](../fullstack/lifecycle.md)
