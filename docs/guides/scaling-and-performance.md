# Multi-Core Scaling, SQLite WAL & Performance Tuning

Out of the box on a single **1 vCPU / 2 GB RAM** server (like a \$12 DigitalOcean Droplet), **Orbita v0.3.0** sustains **19,200+ RPS** on baseline JSON, **5,700+ RPS** on dynamic SSR HTML, and **7,000 RPS** on mixed realistic traffic at **`p95 = 18.7 ms`** with `0.0%` errors.

This guide explains how to scale cleanly to multi-core machines and avoid common bottlenecks in large systems.

---

## 1. Multi-Core Architecture (`SO_REUSEPORT` Workers)

A single Orbita process runs one Luau VM (with native JIT) inside a multi-threaded Tokio runtime. To utilize **4, 8, or 16+ CPU cores**, enable multi-core cluster mode via `workers` or `ORBITA_WORKERS`:

```lua
http.serve({
    host    = "0.0.0.0",
    port    = 8080,
    workers = 4, -- or omit and set ORBITA_WORKERS=4
}, app:handler())
```

```mermaid
flowchart TD
    Clients["Incoming TCP / HTTP Traffic"] --> Kernel["Linux/macOS Kernel (SO_REUSEPORT)"]
    Kernel --> W1["Worker #1 (Luau VM + JIT + ob:cache)"]
    Kernel --> W2["Worker #2 (Luau VM + JIT + ob:cache)"]
    Kernel --> W3["Worker #3 (Luau VM + JIT + ob:cache)"]
    Kernel --> W4["Worker #4 (Luau VM + JIT + ob:cache)"]
    W1 & W2 & W3 & W4 --> DB["Shared SQLite WAL Database (4 Readers + 1 Writer)"]
```

### What Is Shared vs Isolated Across Workers

| Resource | Behavior in Multi-Worker Mode | Recommendation |
| :--- | :--- | :--- |
| **SQLite Database (`ob:db` / `ob:sqlite`)** | Shared on disk via **WAL mode** (`busy_timeout=5000`). Concurrent readers never block writers. | Ideal for read-heavy and moderate-write workloads (10k+ writes/s). |
| **Job Queue (`ob:queue`)** | Shared on disk (`_orbita_jobs` table). | Run `cron.every(...)` only when `ORBITA_WORKER_ID == "1"` or in a dedicated worker process. |
| **In-Memory Cache (`ob:cache`)** | **Per-worker process memory** (each worker has its own fast `RwLock` cache). | Use short TTLs (e.g. 30–60s) for read-through caching. If a mutation must invalidate across all workers immediately, prefer short TTLs or store version stamps in SQLite. |
| **Prometheus `/metrics`** | Per-worker counters. | For exact cluster totals behind Nginx/HAProxy, expose metrics per worker or aggregate via your reverse proxy. |

---

## 2. SQLite WAL Best Practices at Scale

Both `ob:db` and `ob:sqlite` automatically enable:
- `PRAGMA journal_mode = WAL`
- `PRAGMA synchronous = NORMAL`
- `PRAGMA busy_timeout = 5000`
- `PRAGMA cache_size = -16000` (16 MiB page cache per connection)
- `prepare_cached` (eliminates SQL re-parsing)
- **4 read-only connections** for concurrent `SELECT` queries

### Rules for High-Throughput Queries

1. **Always add composite indexes** matching your `WHERE` + `ORDER BY` clauses:
   ```sql
   CREATE INDEX idx_posts_tag_id ON posts (tag, id DESC);
   ```
2. **Keep write transactions short:** never call `http.fetch(...)` inside `conn:transaction(...)` — network calls hold the SQLite write lock.
3. **Avoid `OFFSET` on deep pages:** for tables with 1M+ rows, prefer **keyset (cursor) pagination** (`WHERE id < ? ORDER BY id DESC LIMIT 20`).

---

## 3. Reverse Proxy & Compression Tuning

By default, `ob:http` automatically Gzip-compresses compressible responses `>= 1024` bytes.

If **Nginx**, **Caddy**, or **Cloudflare** already handles Gzip/Brotli compression at the edge, disable application-level Gzip to save CPU cycles:

```bash
ORBITA_COMPRESS=0 ob run --allow-net --allow-read --allow-write src/main.tyl
```

Or in Lua:

```lua
http.serve({ host = "0.0.0.0", port = 8080, compress = false }, app:handler())
```

---

## 4. Zero-Copy JSON Caching (`ctx:json_raw`)

For ultra-hot read endpoints where the JSON payload is expensive to assemble, pre-encode once and return it with `ctx:json_raw(str, 200)` to skip Lua→JSON serialization on every cache hit:

```lua
local cache = require("ob:cache")
local json  = require("ob:json")

app:get("/api/catalog/summary", function(ctx)
    local raw_json = cache.remember("catalog:summary:json", 60, function()
        return json.encode(CatalogService.compute_summary())
    end)
    return ctx:json_raw(raw_json, 200)
end)
```
