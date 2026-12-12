# __NAME__

A JSON API built with [Orbita](https://github.com/k-wrk/Orbita): security headers, rate
limiting, JWT, SQLite out of the box.

## Run locally

```bash
just dev        # live reload on http://127.0.0.1:3000, SQLite in storage/app.db
just up         # same API on PostgreSQL (Docker Compose, port 5433), dev profile
just doctor     # is my environment sane? (config, database, migrations, lockfile)
just services   # optional Redis (6380) and MongoDB (27018): REDIS_URL, MONGODB_URL
just down       # stop the development services
```

```bash
curl http://127.0.0.1:3000/api/health
curl http://127.0.0.1:3000/api/v1/items
ob routes       # every route the app registers
```

Without `just`, use the scripts in `ob.toml`: `ob run dev`, `ob doctor`.

## Tests

```bash
just test       # ob test: every *_test.tyl (in-process, no server)
just check      # ob fmt --check && ob lint
```

Generate a model with its migration and a test: `ob g model Post title:string:required`.

## Configuration

Settings live in `config.toml`; every value can be overridden by an environment variable.
Put local secrets in `config.local.toml` (git-ignored; copy `config.local.example.toml`).
The `dev` profile (`config.dev.toml`) is selected by `APP_ENV=dev`.

| Variable | Default | Purpose |
| :--- | :--- | :--- |
| `APP_ENV` | `development` | `production` hides stack traces and the dev profiler |
| `APP_SECRET` | generated in dev | Signs JWTs and signed URLs. **Required in production**, 32+ characters |
| `APP_URL` | `http://127.0.0.1:3000` | Public URL |
| `HOST` / `PORT` | `127.0.0.1` / `3000` | Listen address |
| `DATABASE_URL` | `storage/app.db` | SQLite path, or `postgres://` / `mysql://` URL |
| `CACHE_DRIVER` | `memory` | `memory`, `sqlite` or `redis` |
| `MAIL_DRIVER` | `log` | `log`, `smtp` or `resend` |
| `LOG_LEVEL` / `LOG_FORMAT` | `info` / `json` | Logging |

Before deploying, work through `DEPLOY.md`.

## Structure

```text
ob.toml                    manifest: scripts, permissions, dependencies
config.toml                base configuration (config.dev.toml = dev profile)
justfile                   tasks: dev, up, test, check, migrate, build
docker-compose.yml         PostgreSQL, and optional Redis / MongoDB (dev only)
infra/dev.sh               starts PostgreSQL, migrates, runs the app (just up)
migrations/                SQL migrations (ob g migration / ob g model)
src/main.tyl               entry point
src/app.tyl                router, middleware, shared routes
src/apps/items/            example resource: model, routes, test
src/models/                models made by `ob g model`
docs/decisions.md          architecture decisions
DEPLOY.md                  production checklist
```
