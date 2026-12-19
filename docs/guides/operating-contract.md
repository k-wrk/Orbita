# The Operating Contract

What Orbita does for you in production, what it leaves to the platform, and what to put there. Read
it before you run **more than one instance** or put an app on the public internet.

An *instance* is one `ob` process. With `workers = N` (or `ORBITA_WORKERS`) Orbita starts N
instances of itself behind one port, so everything below about "per instance" is also true per
worker.

## What is per instance

| Concern | What Orbita does | What it does not do | Use instead |
| :--- | :--- | :--- | :--- |
| **TLS** | Optional native HTTPS via `[server] tls_cert` / `tls_key` (PEM, HTTP/1.1 & HTTP/2 ALPN; a half-set or misspelled setting is an error, never plain HTTP; a handshake that takes over 10 s is dropped; `ob doctor` checks the files, that the key matches and the expiry) or `http.serve({ tls = { cert, key } })`. | No ACME at all: Orbita neither obtains nor renews certificates and does not serve `/.well-known/acme-challenge/` (use certbot, Caddy or the platform for issuing and renewal). | Configure PEM certs directly, or terminate TLS at a reverse proxy ([Nginx](../fullstack/deploy-nginx.md), [Cloud](../fullstack/deploy-cloud.md)). |
| **Rate limiting** (`router.rate_limit`) | Sliding window in memory by default, or cluster-wide shared via `store = "redis"` (`on_error = "allow" | "deny"`). The Redis store counts in a **fixed** window (`INCR` + `EXPIRE`): a burst at the edge of two windows can pass up to twice `max`. An invalid `redis_url` is an error at startup. | In-memory store is per instance and cleared on restart. | Pass `store = "redis"` for a shared limit across instances. |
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

and otherwise ` info  01J9Z3K8M2Q4R6T8V0W2X4Y6Z8  GET    /items      200       3.4ms` (the whole id when piped; on a terminal an ellipsis and its last 8 characters), colored on a terminal (status:
green, cyan, yellow, red; a request over 500ms in yellow) and plain when piped, see
[colors](../tooling/doctor-and-routes.md#colors). The health, readiness and metrics probes under
`/_orbita/` and the dev live-reload client under `/__orbita/` are left out, and `ORBITA_ACCESS_LOG=off` turns the log off (for example when
the proxy already writes one). Query strings are never logged, because they often carry tokens.

To keep one id from the proxy to the app, have the proxy set `X-Request-Id` (Nginx:
`proxy_set_header X-Request-Id $request_id;`).

## Deploying more than one instance: a checklist

- [ ] The same `APP_SECRET` (32 characters or more) in every instance.
- [ ] A database every instance can reach (PostgreSQL or MySQL, or one SQLite file on a shared volume).
- [ ] `ob db migrate --yes` as a release step (without a terminal it needs `--yes`, or `CI` set). Running it from every instance at boot is safe, because of the lock.
- [ ] TLS and the hard rate limit at the proxy.
- [ ] `CACHE_DRIVER=redis` if cached data must be consistent.
- [ ] Cron registered once.
- [ ] Health checks on `/_orbita/health` and `/_orbita/ready` ([Production Operations](production-operations.md)).

## Custom builds and Cargo features

Release binaries ship with every backend enabled. When building from source for a smaller binary or
fewer transitive crates, disable default features and enable only the backends you need:

```bash
cargo build --release --no-default-features --features postgres,redis
```

Available Cargo features (all enabled in `default`):

| Feature | Enables |
| :--- | :--- |
| `postgres` | PostgreSQL driver in `ob:db` and `ob db migrate` |
| `mysql` | MySQL driver in `ob:db` and `ob db migrate` |
| `mongo` | `ob:mongo` document store module |
| `redis` | Redis driver for `ob:cache`, `ob:queue`, and `router.rate_limit` |
| `sqs` | Amazon SQS driver for `ob:queue` |
| `rabbitmq` | RabbitMQ driver for `ob:queue` |

SQLite (`rusqlite`) is always compiled in and cannot be disabled. Calling a disabled backend returns
a runtime error naming the missing `--features` flag.

## Architecture decisions

### Single-crate layout (no Cargo workspace split)

Orbita stays a single Cargo crate with modular `src/` submodules and a per-file size budget rather
than splitting into a multi-crate workspace. `ob` is distributed as a standalone binary, not as a
collection of independently published Rust libraries. Backend feature flags already cut unused
dependency subtrees for custom builds without the versioning and trait-boundary overhead of a
workspace split.

### Execution model (Luau JIT, no AOT TypeLua compiler)

Orbita executes TypeLua by stripping type annotations and running on the embedded Luau VM with JIT
compilation (`mlua` `luau-jit`). An ahead-of-time (AOT) compiler to native code or bytecode is
deliberately out of scope: typical web applications spend their time in I/O (database, cache, HTTP,
queues) where Luau's JIT already compiles hot paths natively, while an AOT backend would duplicate
the runtime FFI and debugging surface for minimal end-to-end gain.
