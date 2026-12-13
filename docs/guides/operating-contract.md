# The Operating Contract

What Orbita does for you in production, what it leaves to the platform, and what to put there. Read
it before you run **more than one instance** or put an app on the public internet.

An *instance* is one `ob` process. With `workers = N` (or `ORBITA_WORKERS`) Orbita starts N
instances of itself behind one port, so everything below about "per instance" is also true per
worker.

## What is per instance

| Concern | What Orbita does | What it does not do | Use instead |
| :--- | :--- | :--- | :--- |
| **TLS** | Serves plain HTTP. Cookies are `Secure` in production. | No HTTPS listener, no certificates. | A reverse proxy or the platform ([Nginx](../fullstack/deploy-nginx.md), [Cloud](../fullstack/deploy-cloud.md)). |
| **Rate limiting** (`router.rate_limit`) | A sliding window per client address, held in the instance's memory. | The count is not shared: with 4 instances the effective limit is up to 4 times higher, and a restart clears it. | Limit at the proxy for a hard cluster-wide limit; keep the Orbita limit as a second layer. |
| **In-memory cache** (`CACHE_DRIVER=memory`) | Fast, per instance. | An entry cached on one instance is invisible to the others, and invalidation does not cross instances. | `CACHE_DRIVER=redis` for a shared cache, or short TTLs. |
| **Realtime channels** (`ob:broadcast`, WebSockets, SSE) | Delivers to the clients connected to this instance. | A message published on instance A does not reach clients on instance B. | One instance for realtime, or a shared broker you publish to from every instance. |
| **Metrics** (`/metrics`) | Counters for this instance. | No aggregation. | Scrape every instance and sum in Prometheus. |
| **Scheduled jobs** (`cron.every`) | Runs in the process that registered it. | Does not elect a leader: N instances run the job N times. | Register cron in one instance (`ORBITA_WORKER_ID == "1"`) or a dedicated worker. |
| **Sessions and tokens** | Signed cookies and JWTs are stateless, so any instance accepts them. | They need the **same `APP_SECRET`** everywhere. | Set one secret in the environment of every instance. |

## What is shared

| Concern | How |
| :--- | :--- |
| **Database** | Whatever you point `[database]` at: one SQLite file (WAL), PostgreSQL or MySQL. |
| **Job queue** (`ob:queue`) | The database you point `[queue]` at (by default the application's own), Redis, SQS or RabbitMQ: every instance and every `ob worker` takes jobs from the same queue. |
| **Migrations** | One instance migrates at a time. Two deploys that start together apply each migration once: the second waits (up to `ORBITA_MIGRATION_LOCK_TIMEOUT` seconds, 120 by default), then finds nothing to do. |
| **Uploads** (`ob:storage`) | Local disk is per machine; use S3 or R2 when more than one machine serves uploads. |

The job queue follows the database by default: on PostgreSQL or MySQL, instances on different
machines share one queue. On SQLite it is shared only by processes that see the same file, so on
several machines either use PostgreSQL/MySQL, or set `[queue] driver = "redis"` (or `sqs`, `rabbitmq`).
Jobs run in `ob worker` processes, not in the web instances; see [Background jobs in production](background-jobs.md).
`ob:cron` is the one thing here that stays per process: use `queue.schedule` for work that must run
once for the whole fleet.

## Limits that are built in

| Limit | Value | Change it with |
| :--- | :--- | :--- |
| Request body | 10 MiB | `max_body_size` in `http.serve` |
| Reading the body | 30 s | not configurable |
| Reading the headers | 15 s | not configurable |
| A handler | 60 s, then `504 Gateway Timeout` | not configurable |
| Simultaneous connections | 512 per instance | `ORBITA_MAX_CONNECTIONS` |
| Shutdown | On `SIGTERM` or `SIGINT` it stops accepting connections and finishes the requests in flight for up to 5 s | not configurable |

Put the long-running work in a [job](../stdlib/jobs.md) instead of a request.

## Finding a request in the logs

Every request has an id. A client or proxy can send `X-Request-Id`; otherwise Orbita makes one, a [ULID](https://github.com/ulid/spec) (26 characters, sorted by time, so
ids in a log come in the order the requests arrived). It
comes back in the `X-Request-Id` response header and as `request_id` in every
[problem document](error-responses.md), and every `ob:log` line written while the request runs carries
it in `context.request_id`. A W3C `traceparent` header is logged as `context.trace_id`.

When a user reports a problem, ask for the `request_id` from the error:

```bash
grep '"request_id":"01J9Z3K8M2Q4R6T8V0W2X4Y6Z8"' app.log
```

The server also writes **one access line per request**, so a request that logs nothing itself can
still be found by its id. In production (or with `LOG_FORMAT=json`) it is JSON:

```json
{"ts":1765554987000,"level":"info","msg":"request","fields":{"method":"GET","path":"/items","status":200,"duration_ms":3.42,"request_id":"01J9Z3K8M2Q4R6T8V0W2X4Y6Z8"}}
```

and otherwise `[info] [01J9Z3K8M2Q4R6T8V0W2X4Y6Z8] GET    /items 200 3.4ms`, colored on a terminal (status:
green, cyan, yellow, red; a request over 500ms in yellow) and plain when piped, see
[colors](../tooling/doctor-and-routes.md#colors). The health, readiness and metrics probes under
`/_orbita/` and the dev live-reload client under `/__orbita/` are left out, and `ORBITA_ACCESS_LOG=off` turns the log off (for example when
the proxy already writes one). Query strings are never logged, because they often carry tokens.

To keep one id from the proxy to the app, have the proxy set `X-Request-Id` (Nginx:
`proxy_set_header X-Request-Id $request_id;`).

## Deploying more than one instance: a checklist

- [ ] The same `APP_SECRET` (32 characters or more) in every instance.
- [ ] A database every instance can reach (PostgreSQL or MySQL, or one SQLite file on a shared volume).
- [ ] `ob db migrate` as a release step. Running it from every instance at boot is safe, because of the lock.
- [ ] TLS and the hard rate limit at the proxy.
- [ ] `CACHE_DRIVER=redis` if cached data must be consistent.
- [ ] Cron registered once.
- [ ] Health checks on `/_orbita/health` and `/_orbita/ready` ([Production Operations](production-operations.md)).
