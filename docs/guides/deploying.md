# Deploying

You have a working app ([Your First API](first-api.md)). This page helps you pick where it runs and
lists what must be true before it does. Each target has its own full guide.

## 1. Pick a target

| You have | Use | Guide |
| :--- | :--- | :--- |
| A VPS or a bare server | Binary + systemd behind Nginx | [Nginx & systemd](../fullstack/deploy-nginx.md) |
| A server you push to over SSH, with zero downtime | Konvey | [Konvey](../fullstack/deploy-konvey.md) |
| Containers | A small image holding one binary | [Docker & Compose](../fullstack/deploy-docker.md) |
| A managed platform | Fly.io, Railway or Render | [Cloud](../fullstack/deploy-cloud.md) |
| A Kubernetes cluster | Deployment + probes | [Kubernetes](../fullstack/deploy-kubernetes.md) |

All of them run the same thing: the single binary from `ob build --compile`. There is no runtime to
install on the target.

## 2. What must be true in production

| Requirement | Effect |
| :--- | :--- |
| `APP_ENV=production` | Turns off debug pages and stack traces in responses. |
| `APP_SECRET` | A random value from the environment (`openssl rand -hex 32`). Signs tokens, sessions and signed URLs. Rotating it invalidates them. |
| A database that survives restarts | A file on a persistent volume for SQLite, or `DATABASE_URL` for PostgreSQL or MySQL. |
| TLS in front | A proxy or the platform terminates it. Cookies are `Secure`. |
| Migrations applied | Run `ob db migrate --yes` (or `ob db prepare --yes`) as a deploy step. Instances that start together are safe: one migrates at a time. |

`DEPLOY.md` in your project is the same list as a checklist with the security items (CORS, CSRF,
rate limiting, narrow `[permissions]`).

## 3. Check before you ship

```bash
ob doctor
```

With `APP_ENV=production` set, `ob doctor` also checks the production items (secret, TLS-related
settings, database URL). Fix every `fail`; read every `warn`.

## 4. Tell the platform when the app is healthy

Every app answers two endpoints with no code:

| Endpoint | Answers | Use it as |
| :--- | :--- | :--- |
| `GET /_orbita/health` | `200` while the process runs | liveness probe |
| `GET /_orbita/ready` | `200` when the database, queue and cache respond, `503` otherwise | readiness probe and load-balancer check |

```bash
curl -s http://127.0.0.1:3000/_orbita/ready
```

```json
{"status":"ready"}
```

`?verbose=1` lists each subsystem. Details in [Production Operations](production-operations.md).

## 5. After the first deploy

- Read the logs and metrics: [Production Operations](production-operations.md).
- Back up the database before you need it.
- Plan for more traffic: [Multi-Core Scaling & Tuning](scaling-and-performance.md).
- When you upgrade Orbita, read the [CHANGELOG](https://github.com/k-wrk/Orbita/blob/main/CHANGELOG.md)
  and the [Deprecations](deprecations.md) page first.
