# Queue Worker & Operations (`ob worker`, `ob queue`)

Two commands run and look after [`ob:queue`](../stdlib/jobs.md): `ob worker` takes jobs and runs them,
`ob queue` shows and changes what is in the queue. Both read `[queue]` from `config.toml` and work with
every driver.

## `ob worker`

```bash
ob worker                                   # src/worker.tyl (or .lua), queue "default"
ob worker --queue critical,default          # critical is always served before default
ob worker --concurrency 8 --grace 45
ob worker src/other_worker.tyl --stop-when-empty
```

The worker first runs its entry file, which must `require` the modules that call `queue.define`, and then
takes jobs until it is told to stop. Without a file it tries `src/worker.tyl`, `src/worker.lua`,
`worker.tyl` and `worker.lua`; `ob init` creates `src/worker.tyl` for you.

| Flag | Default | Meaning |
| :--- | :--- | :--- |
| `--queue q1,q2` | `default` | Queues to serve, in priority order |
| `--concurrency N` | `1` | Jobs running at the same time. They share one interpreter and overlap while they wait on I/O |
| `--max-jobs N` | unlimited | Stop after this many jobs |
| `--max-time SECS` | unlimited | Stop after this many seconds |
| `--sleep SECS` | `1` | Wait between polls when nothing is ready |
| `--stop-when-empty` | off | Exit when no job is ready, instead of waiting for more |
| `--grace SECS` | `30` | After SIGTERM, how long running jobs may finish |

Permission flags (`--allow-net`, `-A`, ...) work as in `ob run`; the worker also reads the project's
`[permissions]`. Jobs that call `http.fetch` need `net` for those hosts.

### Stopping

`SIGTERM` and `SIGINT` (Ctrl-C) stop the worker from taking new jobs and give the running ones `--grace`
seconds. A job still running after that is released and runs again, on this or another worker. Set the platform's stop timeout a little above `--grace`
(`terminationGracePeriodSeconds` in Kubernetes, `TimeoutStopSec` in systemd).

### What it does besides running jobs

- **Timeouts**: a handler that runs past its job's `timeout` is interrupted and the attempt fails.
- **Retries**: a failed attempt is retried after its `backoff`, until `tries` is used up; then the job
  is failed and its `on_failure` job, if any, is queued.
- **Schedules**: `queue.schedule` entries are dispatched once per tick across all the workers.
- **Maintenance every 30 s**: finished jobs older than `[queue] keep_done` / `keep_failed` are removed and
  the queue-depth gauges are refreshed.

Run several workers (processes, containers) on the same queue to scale out; a job is given to one
of them at a time.

## `ob queue`

```bash
ob queue stats                  # pending, running, done, failed and the oldest ready job's age
ob queue stats mailers
ob queue failed                 # the failed jobs, newest first, with their last error
ob queue retry 42               # put one failed job back
ob queue retry all
ob queue forget 42              # delete one failed job
ob queue flush                  # delete every failed job
ob queue prune                  # delete finished jobs older than [queue] keep_done / keep_failed
ob queue pause mailers          # stop handing out jobs of a queue (workers keep running)
ob queue resume mailers
ob queue check-driver           # run the driver contract against the configured driver
ob queue import-legacy          # move jobs waiting in the _orbita_jobs table into the queue
```

| Command | Does |
| :--- | :--- |
| `stats [queue]` | Counts for a queue (default `default`), and the paused queues |
| `failed` | Up to 50 failed jobs: id, queue, name, attempts and the first line of the error |
| `retry <id\|all>` | Failed jobs go back to the queue |
| `forget <id>` | Removes one failed job |
| `flush` | Removes all failed jobs |
| `prune` | Removes done and failed jobs older than the retention |
| `pause [queue]`, `resume [queue]` | Stops and restarts delivery of a queue |
| `check-driver` | Pushes, reserves, releases and fails test jobs on a queue of its own and prints `ok` / `FAIL` per rule; non-zero exit on a failure. Use it on a [custom driver](../guides/queue-drivers.md) |
| `import-legacy` | Moves the jobs waiting in the `_orbita_jobs` table into the queue and marks them `imported`; safe to run twice. See `UPGRADE.md` |

Job ids are numbers with the `database` driver and text with the others. A command the driver
cannot do (`status`, `pause` and `prune` on SQS, for instance) says which driver and which feature.

> [!NOTE]
> `ob queue` opens the same database and queue as your application, so it needs the same permissions
> (the project's `[permissions]`, or `-A`). Put permission flags **before** the subcommand:
> `ob queue -A stats`. With RabbitMQ, `failed`, `retry` and `flush` cover the `default` queue and the
> queues the process itself has used; see [the drivers](../stdlib/jobs.md#drivers).

## In a script or a CI step

```bash
ob worker --stop-when-empty --max-time 300     # drain the queue, at most five minutes
ob queue failed                                # exit 0 either way: read it, or check /metrics
ob doctor                                      # includes the queue backend
```

`ob doctor` checks that the broker answers, that SQS has credentials and that a custom driver is
registered; `/metrics` and `/_orbita/ready` report the queue while the app runs (see
[Background jobs in production](../guides/background-jobs.md)).
