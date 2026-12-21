# Deploy on Fly.io & Railway

## Introduction

If you prefer a managed cloud platform with global HTTPS, automatic restarts, and zero server administration, Orbita's standalone Docker image deploys cleanly to **Fly.io**, **Railway**, and **Render** in under two minutes.

Both platforms detect your `Dockerfile` automatically and inject secrets via environment variables — which take top priority in Orbita's configuration chain.

---

## Deploying to Fly.io

### 1. Install `flyctl` and Authenticate

```bash
curl -L https://fly.io/install.sh | sh
fly auth login
```

### 2. Create `fly.toml`

Create a `fly.toml` in your project root (or run `fly launch --no-deploy`):

```toml title="fly.toml"
app = "my-orbita-app"
primary_region = "gru" # São Paulo (or iad, fra, sin, etc.)

[build]
  dockerfile = "Dockerfile"

[env]
  APP_ENV      = "production"
  HOST         = "0.0.0.0"
  PORT         = "3000"
  DATABASE_URL = "/app/storage/app.db"
  CACHE_DRIVER = "sqlite"
  LOG_FORMAT   = "json"

[http_service]
  internal_port       = 3000
  force_https         = true
  auto_stop_machines  = "stop"
  auto_start_machines = true
  min_machines_running = 1

  [[http_service.checks]]
    interval = "15s"
    timeout  = "3s"
    method   = "GET"
    path     = "/_orbita/ready"

[[mounts]]
  source      = "orbita_data"
  destination = "/app/storage"
```

### 3. Create the Persistent Volume & Set Secrets

```bash
# Create a 1 GB persistent volume for SQLite WAL database & cache
fly volumes create orbita_data --region gru --size 1

# Set your production APP_SECRET (never committed to Git)
fly secrets set APP_SECRET="$(openssl rand -hex 32)"

# Deploy!
fly deploy
```

!!! tip "Using Managed Postgres on Fly.io"
    If you want to scale horizontally across multiple Fly Machines, attach a Postgres database (`fly postgres create` + `fly postgres attach`) instead of a SQLite volume. Fly automatically injects `DATABASE_URL` into your machines.

---

## Deploying to Railway

Railway builds your `Dockerfile` directly from your GitHub repository with zero configuration files:

1. Push your Orbita project (including the `Dockerfile` from [Deploy with Docker & Compose](deploy-docker.md)) to GitHub.
2. In the **Railway Dashboard**, click **New Project → Deploy from GitHub repo** and select your repository.
3. *(Optional)* Add a **PostgreSQL** and/or **Redis** service inside the same Railway project.
4. Open your Orbita service's **Variables** tab and set:
   - `APP_ENV=production`
   - `APP_SECRET=<output of openssl rand -hex 32>`
   - `HOST=0.0.0.0`
   - `DATABASE_URL=${{Postgres.DATABASE_URL}}` *(if using Railway Postgres)*
   - `CACHE_DRIVER=redis` and `REDIS_URL=${{Redis.REDIS_URL}}` *(if using Railway Redis)*
5. Under **Settings → Networking**, click **Generate Domain** and set the healthcheck path to `/_orbita/ready`.

Railway automatically injects `PORT`, which Orbita reads with top precedence over `config.toml`.

---

## Deploying to Render

Render also supports native Docker deploys:

1. Create a new **Web Service** connected to your GitHub repo and select **Docker** as the runtime.
2. Set **Environment Variables**: `APP_ENV=production`, `APP_SECRET`, `HOST=0.0.0.0`, and `DATABASE_URL` (pointing to a Render PostgreSQL instance or a mounted Render Persistent Disk at `/app/storage/app.db`).
3. Set **Health Check Path** to `/_orbita/ready` and click **Create Web Service**.
