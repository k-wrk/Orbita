# Production Operations, Docker & Backups

> Shipping for the first time? Start with [Deploying](deploying.md), then come back here for operating it.

Running Orbita in production is refreshingly simple because your entire app ships as a single self-contained binary (or a ~150 MB slim container) with no external runtime dependencies.

---

## 1. Production Multi-Stage Dockerfile

```dockerfile
# syntax=docker/dockerfile:1
FROM rust:1-slim-bookworm AS builder
RUN apt-get update && apt-get install -y --no-install-recommends \
    build-essential pkg-config git ca-certificates \
    && rm -rf /var/lib/apt/lists/*
# Pin the Orbita release you run: replace vX.Y.Z with its tag (for example the one `ob --version` prints).
RUN cargo install --git https://github.com/k-wrk/Orbita.git --tag vX.Y.Z --root /out orbita-cli

WORKDIR /app
COPY . .
RUN /out/bin/ob build src/main.tyl --compile \
    --allow-net=0.0.0.0:8080 \
    --allow-read=/data \
    --allow-write=/data \
    --allow-env \
    -o /out/app-server

FROM debian:bookworm-slim AS runtime
RUN useradd -r -u 10001 orbita && mkdir -p /data && chown orbita:orbita /data
COPY --from=builder /out/app-server /usr/local/bin/app-server

USER orbita
ENV APP_ENV=production
ENV LOG_FORMAT=json
ENV HOST=0.0.0.0
ENV PORT=8080
ENV ORBITA_DB=/data/app.db
ENV ORBITA_COMPRESS=0

EXPOSE 8080
HEALTHCHECK --interval=15s --timeout=3s --retries=3 \
  CMD curl -fsS http://127.0.0.1:8080/_orbita/ready || exit 1

CMD ["/usr/local/bin/app-server"]
```

---

## 2. Healthchecks (`/_orbita/health` & `/_orbita/ready`)

Every Orbita app answers two probe endpoints with no code. They are served before your routes and
before middleware, so a rate limit or an auth rule never blocks a probe.

| Path | Meaning | Answers |
| :--- | :--- | :--- |
| `/_orbita/health` | **Liveness**: the process is up and serving. It checks nothing else, so a slow database cannot get the container restarted. | `200 {"status":"ok"}` |
| `/_orbita/ready` | **Readiness**: the subsystems the app uses can answer. | `200 {"status":"ready"}`, or `503 {"status":"unavailable"}` |

Readiness checks the **database** (once the app has opened `ob:db`'s default connection), the
**queue** (once `ob:queue` is opened) and the **cache** (always; for Redis and SQLite it does a real
round trip). A subsystem the app never uses is not checked.

Add `?verbose=1` to see each one:

```bash
curl -s "http://127.0.0.1:3000/_orbita/ready?verbose=1"
```

```json
{"status":"ready","checks":{"database":{"status":"up"},"cache":{"status":"up","driver":"memory"}}}
```

When a check fails, the verbose body includes its `error` outside production; with `APP_ENV=production`
the error text is left out, because it can name hosts and file paths. Responses carry
`Cache-Control: no-store`. Expose these paths only to your platform's probes if the service is public.

---

## 3. Safe Hot Backups for SQLite WAL

Never back up a live SQLite WAL database with plain `cp app.db` while writes are happening (that can capture an inconsistent snapshot if `-wal` isn't synced).

Use SQLite's online backup API via `sqlite3 .backup` or `VACUUM INTO`:

```bash
# Safe online backup without stopping Orbita
sqlite3 /data/app.db "VACUUM INTO '/backups/app-$(date +%F-%H%M).db';"
```

For continuous point-in-time recovery to S3/R2, run **Litestream** alongside your Orbita service — it streams WAL frames off-box every second with negligible overhead.

---

## 4. `systemd` Hardening & Graceful Restarts

Orbita handles `SIGINT` cleanly and drains in-flight HTTP requests for up to 5 seconds before exiting. Example `/etc/systemd/system/orbita-app.service`:

```ini
[Unit]
Description=Orbita Production Server
After=network-online.target

[Service]
User=orbita
Group=orbita
WorkingDirectory=/srv/orbita-app
Environment="APP_ENV=production"
Environment="LOG_FORMAT=json"
Environment="HOST=127.0.0.1"
Environment="PORT=8080"
Environment="ORBITA_DB=/var/lib/orbita-app/app.db"
Environment="ORBITA_WORKERS=2"
Environment="ORBITA_COMPRESS=0"
ExecStart=/srv/orbita-app/app-server
Restart=always
RestartSec=2
NoNewPrivileges=true
ProtectSystem=strict
ReadWritePaths=/var/lib/orbita-app

[Install]
WantedBy=multi-user.target
```

---

## 5. Alerting Checklist (Prometheus + Grafana)

Scrape `/metrics` (restricted to internal network) and configure alerts on:
- **5xx error rate > 1%** (`rate(orbita_http_requests_total{class="5xx"}[5m])`)
- **p95 latency > 200 ms** (`histogram_quantile(0.95, rate(orbita_http_request_duration_seconds_bucket[5m]))`)
- **Failed background jobs > 0** (poll `q:stats().failed` in an admin endpoint)
