# Multi-Core Scaling, SQLite WAL & Performance Tuning

Out of the box on a single **1 vCPU / 2 GB RAM** server (like a \$12 DigitalOcean Droplet), **Orbita** sustains **19,200+ RPS** on baseline JSON, **5,700+ RPS** on dynamic SSR HTML, and **7,000 RPS** on mixed realistic traffic at **`p95 = 18.7 ms`** with `0.0%` errors.

This guide explains how to scale cleanly to multi-core machines and avoid common bottlenecks in large systems.

---

The numbers for each release, measured against other stacks with the method written down, are in the [benchmarks](https://k-wrk.github.io/orbita-bench/) repository (`k-wrk/orbita-bench`): HTTP, PostgreSQL and WebSockets, at one and four vCPU.

## 1. Multi-Core Architecture (`SO_REUSEPORT` Workers)

A single Orbita process runs one Luau VM (with native JIT) inside a multi-threaded Tokio runtime. To utilize **4, 8, or 16+ CPU cores**, enable multi-core cluster mode via `workers` or `ORBITA_WORKERS`:

```lua
http.serve({
    host    = "0.0.0.0",
    port    = 8080,
    workers = 4, -- or omit and set ORBITA_WORKERS=4
}, app:handler())
```

`workers = "auto"` (or `ORBITA_WORKERS=auto`) starts one worker per CPU the process may use; a container's CPU limit counts.

With several workers, each one runs the async runtime on its share of the CPUs (CPUs divided by workers, at least one thread): four workers on four CPUs use one thread each. A worker has one Lua state behind a lock, so extra threads only wait on it and burn CPU. Measured in a container with four CPUs and four workers, one thread per worker answered a plain-text route about 8% to 10% faster than four. Set `TOKIO_WORKER_THREADS` to choose another number; a value you set reaches the workers as it is. A single worker keeps all the threads.

In a request handler, every statement on PostgreSQL, and from 0.9.26 on MySQL, lets other requests run while the database answers: `db:exec`,
`db:query`, `db:query_one`, the table methods (`Users:find`, `:all`, `:create`, ...) and the query builders (`:all`,
`:first`, `:count`, `:exec`). One worker keeps many requests in flight. Statements inside `db:transaction` still hold the
worker's VM until the answer arrives (the whole transaction runs on one connection, start to finish); for those, more
workers help even on one CPU. Measured on a 1 vCPU container with `/te/queries?queries=20` before this change, 1 worker
answered 338 requests a second, 4 workers 846.

### Several statements in one round trip: `db:batch`

```lua
local r = db:batch({
    { "SELECT randomnumber FROM world WHERE id = ?", { 17 } },
    { "SELECT randomnumber FROM world WHERE id = ?", { 4021 } },
    { "UPDATE visits SET n = n + 1 WHERE page = ?", { "home" } },
})
-- r[1] and r[2]: lists of rows; r[3]: 1, the number of rows the UPDATE changed
```

On PostgreSQL every statement of the list goes out before the first answer is read, so the batch costs one round trip
however long it is; a request that runs twenty queries one after the other pays twenty. The answer lists, in order, the
rows of each statement that returns rows and the count of changed rows for each one that does not. The statements run on
one connection; outside `db:transaction` each is its own transaction and one that fails does not stop the others (the
call raises the first error), and inside a transaction they share it. On SQLite and MySQL the statements run one after
the other, so the same code works there.

On MySQL each statement runs on a blocking thread that takes a connection from the pool of the `mysql` crate (10 to 100
connections, not configurable yet) while the request waits; the connection of a transaction is the same from `BEGIN` to
`COMMIT`. No MySQL benchmark exists yet, so this release claims the behavior (three 0.4 s statements of three requests
overlap) and no number.

### PostgreSQL connections

Each worker keeps its own pool of PostgreSQL connections, 16 by default (4 before 0.9.20). Measured with 20 sequential queries per request on one vCPU, 4 connections gave about 1,450 requests per second and 16 gave about 1,870; 20 updates went from about 120 to about 505. Change it in the URL, with `?pool=8`
(`pool_size` also works), or for every connection with `ORBITA_DB_POOL`; the size is kept between 1 and 64. Total
connections are workers × pool size, so keep that under the server's `max_connections` (100 by default on PostgreSQL: 8 workers at 16 already open 128, so lower `ORBITA_DB_POOL` or raise the server's limit).

Every connection keeps the statements it has prepared (up to 256 per connection), so a route that runs the same SQL
again does not ask the server to prepare it again.

![Multi-Worker Scaling with SO_REUSEPORT](../assets/diagrams/multi-worker-scaling.svg)

### What Is Shared vs Isolated Across Workers

| Resource | Behavior in Multi-Worker Mode | Recommendation |
| :--- | :--- | :--- |
| **SQLite Database (`ob:db` / `ob:sqlite`)** | Shared on disk via **WAL mode** (`busy_timeout=5000`). Concurrent readers never block writers. | Ideal for read-heavy and moderate-write workloads (10k+ writes/s). |
| **Job Queue (`ob:queue`)** | Shared through the queue backend (the database by default, or Redis/SQS/RabbitMQ). | Run jobs in `ob worker` processes and use `queue.schedule` for periodic work; `cron.every` runs once **per process**. |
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

## Allocator

The default build uses the system allocator. `cargo build --release --features mimalloc` swaps in
[mimalloc](https://github.com/microsoft/mimalloc), which is often faster under many small allocations (the Lua VM
allocates through it too). It is off by default until a benchmark of Orbita itself shows the gain; measure your own
application before you rely on it.
