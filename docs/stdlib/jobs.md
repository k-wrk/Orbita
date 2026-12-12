# Background Jobs (`ob:queue`) & Scheduler (`ob:cron`)

Nothing slow belongs in an HTTP response: emails, webhooks, PDFs and calls to third parties go to a
queue and a **worker** process runs them. `ob:queue` is that queue, inside the binary, with the
database you already have as the default storage. `ob:cron` is the in-process periodic timer.

```lua
-- src/jobs.tyl  (required by the web server AND by the worker)
local queue = require("ob:queue")

queue.define("send_welcome", { queue = "mailers", tries = 5, backoff = { "10s", "1m", "10m" }, timeout = "30s" },
    function(payload, job)
        -- job.id, job.attempt, job.tries, job.queue
        send_mail(payload.email)
        return { sent = true }          -- optional result, kept for queue.status
    end)
```

```lua
-- in a handler
local queue = require("ob:queue")
local id = queue.dispatch("send_welcome", { email = "ana@example.com" })
```

```bash
ob worker                        # runs src/worker.tyl (or src/worker.lua), then takes jobs
ob worker --queue high,default   # priority: "high" is always served before "default"
```

> [!IMPORTANT]
> Definitions live in each process's Lua state. **Put every `queue.define` in a module that both
> the web code and the worker file `require`.** A process that dispatches a job it has not defined
> falls back to the defaults (3 tries, 60 s timeout), and a worker that has not defined it fails the
> job with `no handler is defined for "<name>"`.

## Delivery guarantees

Jobs are delivered **at least once**: a worker that dies after the handler finished but before the
acknowledgement makes the job run again. Write handlers that are safe to repeat (or use
`unique_key`, below). A job is never given to two workers at the same time while its lease holds.

## `queue.define(name, opts?, handler)`

| Option | Default | Meaning |
| :--- | :--- | :--- |
| `queue` | `"default"` | Queue the job goes to |
| `tries` | `3` | Total attempts, the first included (the older `max_retries` still works: tries = retries + 1) |
| `backoff` | `2^attempt` s, capped at 256 s | Seconds (or `"30s"`, `"5m"`) before each retry; a list is used in order and its last value repeats |
| `timeout` | `60` s | A handler that runs longer is stopped and the attempt fails |
| `middleware` | none | List of functions around the handler (see below) |

The handler gets `(payload, job)`. Returning a table/string/number stores it as the job's `result`
(up to 64 KiB); raising an error fails the attempt, and the message is kept as `last_error`.

## `queue.dispatch(name, payload, opts?)`

Returns the job id, or `nil` when `unique_key` found the same job already waiting.

| Option | Meaning |
| :--- | :--- |
| `queue`, `tries`, `backoff`, `timeout` | Override the definition for this job |
| `delay` | Seconds or `"10m"` before the first attempt |
| `unique_key` | Only one job with this key may be waiting or running; a second dispatch returns `nil` |
| `unique_for` | Seconds after which the key is released even if the job is still unfinished |

Inside `conn:transaction(...)` (the `ob:db` connection), a dispatch **waits for the commit**: with the `database` driver the job is in
the same transaction (it exists only if the transaction commits); with every other driver it is sent after
the commit and dropped on rollback. You never get a job for data that was rolled back.

```lua
conn:transaction(function()
    local order = Orders:create({ total = 90 })
    queue.dispatch("send_receipt", { order_id = order.id }, { unique_key = "receipt:" .. order.id })
end)
```

## Looking at a job

| Call | Returns |
| :--- | :--- |
| `queue.status(id)` | `{ id, name, queue, status, attempts, tries, enqueued_at, started_at, finished_at, last_error, result }` — `status` is `pending`, `running`, `done` or `failed` |
| `queue.stats(queue?)` | `{ pending, running, done, failed, oldest_age }` |
| `queue.failed(limit?)` | Failed jobs, newest first |
| `queue.retry(id \| "all")`, `queue.forget(id)`, `queue.flush()` | Put failed jobs back, drop one, drop all |
| `queue.prune()` | Delete finished jobs older than `[queue] keep_done` / `keep_failed` |
| `queue.pause(queue)`, `queue.resume(queue)`, `queue.paused()` | Stop and restart the delivery of a queue (workers keep running) |

Not every driver can answer every call; one that cannot says which driver and which feature
([drivers](#drivers)).

## Chains, middleware and schedules

```lua
-- Each step runs only when the one before it finished. A failure stops the chain and queues
-- `on_failure` with { job, queue, error, payload }.
queue.chain({
    { "render_invoice", { order = 7 } },
    { "email_invoice",  { order = 7 }, { queue = "mailers" } },
}, { on_failure = "alert_ops" })

-- Middleware wraps the handler: (payload, job, next) -> next() or queue.release(seconds)
queue.define("sync_crm", {
    middleware = {
        queue.middleware.without_overlapping("crm:{account}", { release = 10, ttl = 120 }),
        queue.middleware.rate_limit("crm-api", { max = 60, per = 60 }),
    },
}, handler)

-- A release puts the job back without using an attempt.

-- Periodic jobs: dispatched once per tick across all workers.
queue.schedule("nightly_report", { daily_at = "03:00" },  { job = "report", payload = {} }) -- UTC
queue.schedule("heartbeat",      { every = "5m" },        { job = "ping" })
```

`without_overlapping` and `rate_limit` (and `unique_key`) need a place to keep locks and counters:
the `database`, `redis` and custom drivers have one; with `sqs` and `rabbitmq` set `[queue] store`.

## Batches

A batch is a group of jobs watched as one: you learn when all of them finished, and what to do when one fails.

```lua
local id = queue.batch({
    { "import_row", { row = 1 } },
    { "import_row", { row = 2 }, { queue = "imports" } },
}, {
    name = "customers",
    on_success = "import_done",     -- once, when every job succeeded
    on_failure = "import_failed",   -- once, at the first job that fails for good (payload.error)
    on_finish  = "import_cleanup",  -- once, when every job has finished or been skipped
    allow_failures = false,         -- false (default): after a failure the rest of the batch is skipped
})

queue.batch_status(id)  -- { id, total, done, failed, pending, finished, cancelled }, nil when unknown
queue.cancel_batch(id)  -- jobs that have not started are skipped
```

The three callbacks are ordinary jobs (define them with `queue.define`); each receives
`{ batch, name, total, failed }`. A job of a batch cannot have a `unique_key`. The counters are kept
for seven days after the last change, and a job delivered twice is counted once. Batches need the
store counters, so, like unique jobs, `sqs` and `rabbitmq` need `[queue] store`.

## Running the worker

```text
ob worker [file] [--queue q1,q2] [--concurrency 4] [--max-jobs N] [--max-time SECS]
                 [--sleep SECS] [--stop-when-empty] [--grace 30]
```

* Runs up to `--concurrency` jobs at once on one Lua state (jobs share the interpreter; they overlap while waiting on I/O).
* **SIGTERM / SIGINT** stop taking jobs; running jobs get `--grace` seconds, then they are released to be delivered again.
* `ob queue stats | failed | retry <id|all> | forget <id> | flush | prune | pause [q] | resume [q] | check-driver`.
* Metrics on the application's `/metrics`: `orbita_queue_jobs{queue,status}`, `orbita_queue_oldest_job_age_seconds`,
  `orbita_queue_jobs_processed_total`, `orbita_queue_job_duration_seconds`.

## Configuration

```toml
[queue]
driver     = "database"   # database | redis | sqs | rabbitmq | sync | the name of a custom driver
connection = ""           # database driver: a [databases.*] entry; empty = the default connection
keep_done   = "1d"        # finished jobs are kept this long (database, redis)
keep_failed = "14d"
store      = ""           # database | redis: where unique/overlap/rate-limit state lives for sqs, rabbitmq
driver_module = ""        # module that calls queue.register_driver (custom drivers)
redis_url  = ""           # redis driver; falls back to [cache] url, then redis://127.0.0.1/
sqs_region = "us-east-1"  # sqs driver
sqs_endpoint = ""         # sqs driver; empty = the AWS endpoint of the region
prefix     = ""           # names the keys / queues so applications can share a server
amqp_url   = ""           # rabbitmq driver: amqp://user:password@host:5672/vhost
```

## Drivers

| | `database` | `redis` | `sqs` | `rabbitmq` | `sync` |
| :--- | :--- | :--- | :--- | :--- | :--- |
| Storage | the app's database (SQLite, PostgreSQL, MySQL) | Redis ≥ 6.2 Streams | Amazon SQS | quorum queues | none: runs in the caller |
| Delay | any | any | **up to 15 min** | any (wait queues) | – |
| `queue.status`, `failed`, `retry`, `prune` | yes | yes | no (failed list/retry via the `-failed` queue) | list failed | – |
| Pause / resume | yes | yes | no | no | – |
| Dispatch inside `db:transaction` | same transaction | after commit | after commit | after commit | – |
| Unique / overlap / rate limit | built in | built in | needs `[queue] store` | needs `[queue] store` | – |

* **database** needs no extra service; the tables are `_orbita_queue_jobs`, `_orbita_queue_state`, `_orbita_queue_locks`, created on first use. Claims are atomic conditional updates, so any number of workers on any number of machines is safe on PostgreSQL and MySQL. On SQLite every worker must see the same file.
* **sqs** signs requests itself (no AWS SDK); credentials come from `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` (and `AWS_SESSION_TOKEN`). SQS delays a message by at most 15 minutes: a longer `delay` is an error that says so.
* **rabbitmq** keeps the ready jobs in the durable queue `<prefix>.<queue>`, delays in TTL queues that dead-letter back, failures in `<prefix>.<queue>.failed`. RabbitMQ has no lease: a job in a worker that hangs stays there until the job's `timeout` ends it or the connection closes. RabbitMQ cannot list queues by prefix without its management API, so `queue.failed`, `retry` and `flush` (and `ob queue failed`, `retry`, `flush`) look at the `default` queue and at the queues **the process itself has used**: a worker that ran jobs of `mailers` sees `mailers`' failures, `ob queue failed` run from a shell does not. Run those commands from a process that loads the job definitions (the worker), or inspect `<prefix>.<queue>.failed` in the RabbitMQ console.
* **sync** is for tests and local scripts: `dispatch` runs the handler before it returns.
* A **custom driver** is written in Lua: [Writing a queue driver](../guides/queue-drivers.md).

## Testing

```lua
local queue = require("ob:queue")
queue.fake()                                   -- nothing is sent; dispatches are recorded
signup({ email = "ana@example.com" })
queue.assert_pushed("send_welcome", function(p) return p.email == "ana@example.com" end)
queue.assert_not_pushed("send_receipt")
queue.assert_nothing_pushed()
local sent = queue.pushed("send_welcome")       -- the recorded payloads
queue.restore()
```

With `driver = "sync"` (or SQLite and `queue.drain()`) a test runs the handlers itself:
`queue.drain({ queue = "mailers" })` processes what is ready and returns how many ran.

## The `queue.open` API

`queue.open(path)` with `q:push`, `q:process_once` and `q:stats` is the original, polling API. It keeps
working, on the same tables as `queue.dispatch`, but new code should use `queue.define`, `queue.dispatch`
and `ob worker`. `ob queue import-legacy` moves the jobs of the old `_orbita_jobs` table (projects that
used the polling API before the queue got its own tables) into the current queue.

---

## `ob:cron` — Async Scheduler

`ob:cron` runs periodic functions on the process's Tokio runtime. It is **per process**: with four web
workers, `cron.every` runs four times. For work that must run once across the whole fleet, use
`queue.schedule` (above) and a worker.

| Function | Signature | Description |
| :--- | :--- | :--- |
| `cron.every(secs, fn, opts?)` | `(number, () -> nil, table?) -> boolean` | Runs `fn` every `secs` seconds in the background. `opts`: `{ max_runs?: number, immediate?: boolean }`. |
| `cron.sleep(secs)` | `(number) -> nil` | Async non-blocking sleep inside coroutines/handlers. |
