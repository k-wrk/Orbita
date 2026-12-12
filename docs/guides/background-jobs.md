# Background jobs in production

How to take the jobs of [`ob:queue`](../stdlib/jobs.md) from your laptop to production: pick a
driver, run workers, stop them cleanly, watch them.

## 1. Pick a driver

* **Start with `database`.** It uses the database the application already has, a dispatch inside
  `db:transaction` is part of that transaction, and there is nothing else to operate. It scales to many workers
  on PostgreSQL or MySQL.
* **`redis`** when the job rate would load the database or when Redis is already there (Redis ≥ 6.2).
* **`sqs`** or **`rabbitmq`** when the platform already runs them. Both keep unique-job, overlap and
  rate-limit state in `[queue] store` (`database` or `redis`).

## 2. Share the definitions

The web process and the worker are different processes. Put every `queue.define` in one module and
`require` it from both (`ob init` creates `src/jobs.tyl`, required by `src/main.tyl` and `src/worker.tyl`).

## 3. Run the worker

```bash
ob worker --queue critical,default --concurrency 8 --grace 30
```

`--concurrency` jobs overlap on one process while they wait on the network; for CPU-heavy jobs run
more processes instead. Priority is the order of `--queue`.

**systemd**

```ini
[Service]
ExecStart=/usr/local/bin/ob worker --queue critical,default --concurrency 8
Restart=always
KillSignal=SIGTERM
TimeoutStopSec=60
```

**Docker / Kubernetes**: the same command as the container's command, one deployment for the web and
one for the worker, `terminationGracePeriodSeconds` a little above `--grace`. Scale workers by replicas.

On SIGTERM the worker stops taking jobs and gives the running ones `--grace` seconds; whatever is
still running after that is released and runs again elsewhere, so handlers must be safe to repeat.

## 4. Look at it

* `ob queue stats`, `ob queue failed`, `ob queue retry all`.
* `/metrics`: `orbita_queue_jobs{queue,status}` (alert on `pending` growing), `orbita_queue_oldest_job_age_seconds`
  (alert when it passes your tolerance), `orbita_queue_jobs_processed_total{queue,outcome}`, `orbita_queue_job_duration_seconds`.
* `GET /_orbita/ready` includes the queue.
* Every job carries the `request_id` of the request that dispatched it; it appears in the worker's logs.

## 5. Many jobs, one outcome

`queue.chain` runs jobs in order; `queue.batch` runs a group and calls you back once when it succeeded
(`on_success`), at the first failure (`on_failure`) and at the end (`on_finish`). `queue.batch_status(id)` gives
`{ total, done, failed, pending }` for a progress bar. See [`ob:queue`](../stdlib/jobs.md#batches).

## 6. Things that surprise people

* **At least once.** A job can run twice (worker killed after the work, before the acknowledgement).
  Make the effect idempotent or use `unique_key`.
* **Retries use `tries` as the total**, the first attempt included: `tries = 3` runs a failing job three times.
* **A dispatch in a process without the definition** uses the defaults (3 tries, 60 s).
* **`ob:cron` is per process.** Four web workers run `cron.every` four times; use `queue.schedule`
  for "once for the whole fleet".
* **SQS** delays at most 15 minutes; **RabbitMQ** has no lease, so a hung job is ended by its `timeout`.

## 7. Moving from the polling API

The `queue.open()` API (`q:push`, `q:process_once`) still works. To move waiting jobs of the old `_orbita_jobs` table into the new queue run

```bash
ob queue import-legacy
```

once, then replace `q:push` with `queue.dispatch` and the polling `cron.every` loop with `ob worker`.
