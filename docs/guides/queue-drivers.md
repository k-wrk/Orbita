# Writing a queue driver

The built-in drivers (`database`, `redis`, `sqs`, `rabbitmq`) cover most cases. When the jobs must
live somewhere else (a company message bus, a file, another database), a driver can be written in Lua
and used like any other: the worker, retries, backoff, timeouts, chains, middleware and `ob queue`
all work on top of it.

## Registering a driver

```lua
-- src/queue_driver.tyl
local queue = require("ob:queue")

queue.register_driver("mybus", {
    capabilities = { delay = true, stats = true, leases = true },

    push    = function(job) ... return id end,
    reserve = function(queues, limit, lease_secs) ... return { { body = ..., receipt = ..., attempts = 1 } } end,
    ack     = function(receipt, job) ... end,
    release = function(receipt, delay_secs, error, job) ... end,
    fail    = function(receipt, error, job) ... end,
})
```

```toml
[queue]
driver        = "mybus"
driver_module = "src/queue_driver"   # required (with require()) the first time the queue is used
```

The five functions above are required; registration fails at once, naming the missing one.

| Function | Contract |
| :--- | :--- |
| `push(job)` | Store the job. `job.body` is the whole job as JSON text: keep it and hand it back from `reserve`. `job.available_at` is when it may first run (ms since the epoch). Return an id, or `nil`/`false` when the job is a duplicate. |
| `reserve(queues, limit, lease_secs)` | Return up to `limit` ready jobs from the queues, **earlier queues in the list first**, and make each invisible to other callers. Each item is `{ body = <string from push>, receipt = <string you use to find it again>, attempts = <how many times it has been given out, this one included> }`. `lease_secs` is how long the job may stay reserved (`nil`: pick your own, the job's `timeout` plus a margin). A reserved job nobody settles must come back after the lease when `capabilities.leases` is true. |
| `ack(receipt, job)` | The job finished: remove it. |
| `release(receipt, delay_secs, error, job)` | The attempt failed and will be retried: make it ready again after `delay_secs`, remembering `error`. Its `attempts` must keep counting. |
| `fail(receipt, error, job)` | The job ran out of tries: never give it out again; keep it for `ob queue failed` if you can. |

`job` is a table with `id, name, queue, payload` (decoded), `attempts, tries, available_at, unique_key, body`.

## Optional functions

Provide what the backend can do; the rest is refused with *the "mybus" driver does not support …*.

| Function | Enables |
| :--- | :--- |
| `requeue(receipt, delay_secs, job)` | `queue.release(n)` from middleware without using an attempt (default: `release`) |
| `stats(queue)` → `{ pending, running, done, failed, oldest_age }` | `queue.stats`, `ob queue stats`, the metrics |
| `status(id)` → table like `queue.status` | `queue.status` |
| `failed(limit)`, `retry(id\|nil)`, `forget(id)`, `flush()` | `ob queue failed / retry / forget / flush` |
| `prune(done_before_ms, failed_before_ms)` | `queue.prune` and the worker's retention sweep |
| `pause(queue)`, `resume(queue)`, `paused()` | `queue.pause`, `queue.resume` |
| `acquire(key, ttl)`, `release_lock(key)`, `hit(key, window)` | `unique_key`, `without_overlapping` and `rate_limit` (all three together) |
| `add(key, delta, ttl)` → new value, `get(key)` → value or `nil` | `queue.batch`: atomic counters (`add` must be atomic) |
| `reset()` | clearing state between test runs |

`capabilities` is a table of booleans (`delay`, `unique`, `status`, `stats`, `failed`, `prune`, `pause`,
`leases`) plus `delay_max` (seconds, when the backend cannot delay longer).

## Check it

```bash
ob queue check-driver
```

runs the contract against the configured driver on a queue of its own: one delivery per job and
`attempts` counting, payloads that survive intact, retries, failures, `limit`, delays, stats and the
lock store. Each check prints `ok` or `FAIL` with what went wrong, and the exit status is non-zero if any failed.

> [!NOTE]
> A driver written in Lua runs inside the Lua state of the process that uses it, so keep `reserve`
> and `push` fast, and do network calls through `ob:http`/`ob:db`, which are async-safe.
