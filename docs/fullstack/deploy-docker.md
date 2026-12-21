# Deploy with Docker & Compose

> Not sure which target fits? See [Deploying](../guides/deploying.md).

## Introduction

Because **Orbita** compiles your entire TypeLua application — routes, `.html` templates, CSS, and Islands — into a **single standalone native binary** (`ob build --compile`), your production Docker image needs **no Rust toolchain, no Node.js, and no Lua runtime**. The resulting container image is tiny (~25–35 MB), starts in milliseconds, and behaves identically on your laptop, in CI, and in production.

---

## Multi-Stage Production `Dockerfile`

Create a `Dockerfile` at the root of your Orbita project. The first stage compiles your standalone binary, and the second stage copies only the compiled executable into a minimal Debian slim runtime:

```dockerfile
# Stage 1: Build standalone Orbita executable
FROM debian:bookworm-slim AS builder

RUN apt-get update && apt-get install -y --no-install-recommends curl ca-certificates && rm -rf /var/lib/apt/lists/*
RUN curl -fsSL https://k-wrk.github.io/Orbita/install.sh | sh
ENV PATH="/root/.local/bin:${PATH}"

WORKDIR /app
COPY . .

# Compile into a single binary with embedded public/ and migrations/
RUN ob build src/main.tyl --compile --embed 'public/**' --embed 'migrations/**' -o /app/server

# Stage 2: Minimal production runtime (~28 MB)
FROM debian:bookworm-slim AS runtime

RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl && rm -rf /var/lib/apt/lists/*
RUN useradd -m -u 10001 orbita

WORKDIR /app
COPY --from=builder /app/server /usr/local/bin/server
COPY --from=builder /app/config.toml /app/config.toml
COPY --from=builder /app/migrations /app/migrations
RUN mkdir -p /app/storage && chown -R orbita:orbita /app

USER orbita

ENV APP_ENV=production
ENV HOST=0.0.0.0
ENV PORT=3000

EXPOSE 3000

HEALTHCHECK --interval=15s --timeout=3s --start-period=5s --retries=3 \
  CMD curl -fsS http://127.0.0.1:3000/_orbita/ready || exit 1

CMD ["server"]
```

### Recommended `.dockerignore`

Keep your Docker build context fast and prevent local secrets or dev databases from ever entering the image:

```gitignore
.git
.ob
dist
config.local.toml
.env
storage/*.db
storage/*.db-*
storage/*.migrate.lock
```

---

## Running with Docker Compose (PostgreSQL + Redis)

For multi-container deployments with **PostgreSQL** and **Redis**, Orbita's 12-Factor configuration picks up `DATABASE_URL`, `CACHE_DRIVER`, `REDIS_URL`, and `APP_SECRET` automatically from environment variables:

```yaml
# docker-compose.yml
services:
  app:
    build: .
    restart: unless-stopped
    ports:
      - "3000:3000"
    environment:
      APP_ENV: production
      APP_SECRET: "${APP_SECRET}"
      HOST: "0.0.0.0"
      PORT: "3000"
      DATABASE_URL: "postgres://orbita:${DB_PASSWORD}@postgres:5432/orbita"
      CACHE_DRIVER: "redis"
      REDIS_URL: "redis://redis:6379/0"
      LOG_FORMAT: "json"
    depends_on:
      postgres:
        condition: service_healthy
      redis:
        condition: service_healthy

  postgres:
    image: postgres:16-alpine
    restart: unless-stopped
    environment:
      POSTGRES_USER: orbita
      POSTGRES_PASSWORD: "${DB_PASSWORD}"
      POSTGRES_DB: orbita
    volumes:
      - pg_data:/var/lib/postgresql/data
    healthcheck:
      test: ["CMD-SHELL", "pg_isready -U orbita"]
      interval: 5s
      timeout: 3s
      retries: 10

  redis:
    image: redis:7-alpine
    restart: unless-stopped
    healthcheck:
      test: ["CMD", "redis-cli", "ping"]
      interval: 5s
      timeout: 3s
      retries: 10

volumes:
  pg_data:
```

Start the entire stack with:

```bash
export APP_SECRET="$(openssl rand -hex 32)"
export DB_PASSWORD="$(openssl rand -hex 16)"
docker compose up -d --build
```

---

## Running with SQLite WAL in Docker

If you prefer **SQLite WAL** (zero external database container) with persistent SQLite caching, mount a named volume on `/app/storage` so your database and cache survive container rebuilds:

```yaml
services:
  app:
    build: .
    restart: unless-stopped
    ports:
      - "3000:3000"
    environment:
      APP_ENV: production
      APP_SECRET: "${APP_SECRET}"
      DATABASE_URL: "/app/storage/app.db"
      CACHE_DRIVER: "sqlite"
    volumes:
      - orbita_storage:/app/storage

volumes:
  orbita_storage:
```

!!! warning "Never Store SQLite Inside the Container Layer"
    Always mount a persistent volume (like `orbita_storage:/app/storage`) when using SQLite in Docker. Otherwise, every `docker compose up --build` will wipe your database.

---

## Next Steps

- Automate SSH Docker deploys with zero-downtime Blue/Green and automatic rollbacks using **[Deploy with Konvey](deploy-konvey.md)**.
- Deploying to managed PaaS? See **[Deploy on Fly.io & Railway](deploy-cloud.md)**.
