# Observability: Structured Logging (`ob:log`) & Prometheus `/metrics`

Production systems need machine-parseable logs and real-time latency/error visibility from day one. Orbita ships both natively with near-zero atomic overhead.

---

## Structured Logging (`ob:log`)

```lua
local log = require("ob:log")

log.set_level("info") -- "debug" | "info" | "warn" | "error"

log.debug("cache lookup", { key = "user:42" })
log.info("order created", { order_id = 1042, total = 149.90 })
log.warn("slow query detected", { duration_ms = 240, table = "invoices" })
log.error("payment gateway timeout", { provider = "stripe", retry = 2 })
```

### Output Format (Dev vs Production)

- **Development (default):** human-readable console lines (`[info] order created {"order_id":1042,"total":149.9}`).
- **Production (`APP_ENV=production` or `LOG_FORMAT=json`):** structured single-line JSON ready for Datadog, Grafana Loki, CloudWatch, or Vector:

```json
{"fields":{"order_id":1042,"total":149.9},"level":"info","msg":"order created","ts":1796164200123}
```

`warn` and `info`/`debug` write to `stdout`; `error` writes to `stderr`.

### Request Correlation ID Middleware

```lua
local crypto = require("ob:crypto")
local log    = require("ob:log")

local function request_logger()
    return function(ctx, next)
        local req_id = ctx.headers["x-request-id"] or crypto.random_hex(8)
        ctx.request_id = req_id
        local res = next()
        log.info("http_request", {
            req_id = req_id,
            method = ctx.method,
            path   = ctx.path,
            status = type(res) == "table" and res.status or 200,
        })
        return res
    end
end
```

---

## Access log

`http.serve` writes one line per finished request: request id (a ULID), method, path (no query string), status
and duration, in fixed columns, for example ` info  01J9Z3K8M2Q4R6T8V0W2X4Y6Z8  GET    /items      200       3.4ms`, colored on a terminal. On a terminal the id is shortened to an ellipsis and its last 8 characters (`…X4Y6Z8`) and a path longer than 32 characters is cut; a pipe, a file or CI keeps the whole id and path, so a request can be found by the id the client received.
JSON in production and with `LOG_FORMAT=json`, text otherwise. Probes under `/_orbita/` and the dev
live-reload client under `/__orbita/` are skipped; `ORBITA_ACCESS_LOG=off` disables it. When stdout is a pipe or a file the lines are written in batches, every 50 ms and at shutdown, instead of one write per request (`ORBITA_ACCESS_LOG_BUFFER=off` writes each line at once; a panic and a normal stop write what is buffered; a server killed with `SIGKILL` cannot, and loses the last 50 ms). See
[the operating contract](../guides/operating-contract.md#finding-a-request-in-the-logs).

## Prometheus `/metrics` (`router.metrics()`)

Every request handled by `ob:http` is automatically recorded using lock-free Rust atomics (`AtomicU64`). Mount `router.metrics()` to expose them in standard Prometheus text exposition format (`text/plain; version=0.0.4; charset=utf-8`):

```lua
local http   = require("ob:http")
local router = require("ob:router")

local app = router.new()
    :use(router.metrics({ path = "/metrics" }))
    :get("/api/ping", function(ctx)
        return ctx:json({ ok = true })
    end)

http.serve({ host = "0.0.0.0", port = 8080 }, app:handler())
```

### Exposed Metrics

| Metric | Type | Description |
| :--- | :--- | :--- |
| `orbita_http_requests_total{class="2xx_3xx\|4xx\|5xx"}` | Counter | Total HTTP responses grouped by status class. |
| `orbita_http_requests_in_flight` | Gauge | Currently active in-flight HTTP requests. |
| `orbita_http_request_duration_seconds_bucket` | Histogram | Latency buckets (`5ms`, `10ms`, `25ms`, `50ms`, `100ms`, `250ms`, `500ms`, `1000ms`, `+Inf`). |
| `orbita_cache_templates_cached` | Gauge | Compiled `.html` templates cached in memory. |
| `orbita_cache_assets_cached` | Gauge | Content-hashed static asset ETags cached in memory. |
| `orbita_queue_jobs{queue,status}` | Gauge | Jobs by status, as last measured by a worker (every 30 s). |
| `orbita_queue_oldest_job_age_seconds{queue}` | Gauge | Age of the oldest job that is ready to run: alert when it grows. |
| `orbita_queue_jobs_processed_total{queue,outcome}` | Counter | Jobs this process ran, by outcome (`done`, `retried`, `failed`). |
| `orbita_queue_job_duration_seconds` | Histogram | Time spent running jobs. |

The queue series appear once the process uses `ob:queue`; scrape the **worker** for the processed and duration series.

You can also retrieve the Prometheus metrics string programmatically anywhere via `require("ob:log").metrics()`.

### Prometheus Scrape Config (`prometheus.yml`)

```yaml
scrape_configs:
  - job_name: "orbita-app"
    scrape_interval: 15s
    static_configs:
      - targets: ["127.0.0.1:8080"]
```

> [!WARNING]
> In production, restrict `/metrics` at Nginx or firewall level so it is only reachable from your internal monitoring network (not the public internet).
