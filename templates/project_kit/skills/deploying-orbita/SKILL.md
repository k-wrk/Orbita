---
name: deploying-orbita
description: Use when preparing an Orbita project for production: configuration and secrets, building a single binary, Docker, health checks and the pre-deploy checklist.
---

# Deploying Orbita apps

Start with `DEPLOY.md` in this project and `ob doctor`. Guides:
https://k-wrk.github.io/Orbita/guides/production-operations/ and the deploy pages under
https://k-wrk.github.io/Orbita/fullstack/ (Docker, Nginx, Kubernetes, Fly.io/Railway, Konvey).

## Checklist

1. `ob doctor` passes with the production environment variables set.
2. `APP_ENV=production` and a real `APP_SECRET` of 32+ random characters
   (`openssl rand -hex 32`). Keep it out of git and out of `config.toml`; use the platform's
   secret store or `config.local.toml` on the host.
3. `DATABASE_URL` points at PostgreSQL or MySQL if more than one instance runs. SQLite is for a
   single node with a persistent volume.
4. Migrations run on deploy: `ob db migrate --yes` before the new version takes traffic (without a terminal and without `CI` set it refuses unless `--yes` is given).
5. `ob fmt --check && ob lint && ob test` are green in CI.

## Build

```bash
ob build src/main.tyl --compile -o dist/app      # one self-contained binary
```

Embedded files come from `[embed]` in `ob.toml`. The binary is sandboxed by the permissions
given at build time (`--allow-net=0.0.0.0:8080 --allow-read=/data --allow-write=/data --allow-env`);
grant the least that works.

## Run

- Bind `HOST=0.0.0.0`, set `PORT`, log as JSON (`LOG_FORMAT=json`).
- Expose a liveness and a readiness endpoint and wire them to the platform's health check.
- Run as a non-root user and give the process one writable data directory.
- Do not run `just up` / `infra/dev.sh` in production: that Compose file is for development only.
