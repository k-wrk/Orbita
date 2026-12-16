# Deploy with Konvey (SSH + Zero-Downtime)

## Introduction

**[Konvey](https://github.com/k-wrk/Konvey)** is a fast, stack-agnostic native TUI/CLI for deploying Docker applications over SSH — featuring preflight checks, managed or Docker PostgreSQL/MySQL databases, Redis, automatic rollbacks, Nginx Blue/Green zero-downtime deploys, and SSH-streamed secrets (`umask 077`, with zero plaintext secrets left in `/tmp`).

Pairing **Orbita** with **Konvey** gives you a complete, self-hosted PaaS experience on any Linux VPS (DigitalOcean, Hetzner, Linode, AWS EC2) with a single JSON config file and zero Kubernetes complexity.

---

## 1. Install Konvey

Install Konvey on your local machine (macOS or Linux):

```bash
curl -fsSL https://raw.githubusercontent.com/k-wrk/Konvey/main/install.sh | sh
```

Verify the installation:

```bash
konvey --version
```

---

## 2. Prepare Your Orbita Project

Make sure your Orbita project has:

1. A production **`Dockerfile`** (see [Deploy with Docker & Compose](deploy-docker.md)) exposing port `3000`.
2. A health endpoint so Konvey can verify your container is healthy before switching Nginx traffic. Orbita already serves **`/_orbita/ready`** (it checks your database, cache and queue), so there is nothing to write.

---

## 3. Create Your Konvey Deployment Profile (`orbita-app.json`)

Konvey uses a clean JSON profile describing your server, container, database, Redis cache, secrets, and zero-downtime strategy:

```json title="orbita-app.json"
{
  "app": {
    "name": "orbita-desk",
    "url": "https://desk.example.com",
    "remoteDir": "/opt/orbita-desk"
  },
  "source": {
    "repo": "https://github.com/your-org/orbita-desk.git",
    "branch": "main",
    "strategy": "local-archive"
  },
  "server": {
    "host": "146.190.1.10",
    "user": "root",
    "port": 22,
    "sshKey": "~/.ssh/id_ed25519"
  },
  "container": {
    "bindIp": "127.0.0.1",
    "hostPort": 3000,
    "greenHostPort": 3001,
    "port": 3000,
    "memory": "512M",
    "healthcheck": "/_orbita/ready"
  },
  "database": {
    "mode": "docker",
    "engine": "postgres",
    "format": "uri",
    "name": "orbita_desk",
    "user": "orbita",
    "password": "env:DB_PASSWORD",
    "envKeys": {
      "url": "DATABASE_URL"
    }
  },
  "services": {
    "redis": true
  },
  "deploy": {
    "zeroDowntime": "nginx-blue-green",
    "autoRollback": true,
    "pruneImages": true,
    "postDeployCmd": "ob db migrate --yes"
  },
  "env": {
    "APP_ENV": "production",
    "APP_URL": "https://desk.example.com",
    "CACHE_DRIVER": "redis",
    "LOG_FORMAT": "json"
  },
  "secrets": {
    "APP_SECRET": "env:APP_SECRET"
  }
}
```

### Why This Pairing Works So Well
- **`strategy: "local-archive"`**: Konvey runs `git archive` locally and streams your source over SSH — you never need Git deploy keys on your VPS.
- **`database.envKeys.url = "DATABASE_URL"`**: Konvey provisions PostgreSQL and injects `DATABASE_URL` directly into the container, which Orbita's `ob:db` and `ob:config` pick up automatically.
- **`secrets.APP_SECRET = "env:APP_SECRET"`**: Konvey resolves `APP_SECRET` from your local shell (or CI secrets) and streams it securely over SSH `stdin` with `umask 077`.
- **`zeroDowntime: "nginx-blue-green"`**: Konvey boots the new Orbita container on `greenHostPort` (`3001`), polls `/healthz` until healthy, switches Nginx atomically, and rolls back automatically if anything fails.

---

## 4. Run Your First Deploy

Simulate the entire deploy first with `--dry-run`:

```bash
export APP_SECRET="$(openssl rand -hex 32)"
export DB_PASSWORD="$(openssl rand -hex 16)"

konvey -c ./orbita-app.json --dry-run
```

When everything looks green, launch the interactive TUI deploy:

```bash
konvey -c ./orbita-app.json
```

---

## 5. Automated CI/CD Deploys (GitHub Actions)

Konvey also runs headlessly in CI/CD with `--ci`. Add a workflow that deploys your Orbita app automatically on every push to `main`:

```yaml title=".github/workflows/deploy.yml"
name: Deploy with Konvey

on:
  push:
    branches: [main]

jobs:
  deploy:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4

      - name: Install Konvey
        run: curl -fsSL https://raw.githubusercontent.com/k-wrk/Konvey/main/install.sh | sh

      - name: Setup SSH Key
        run: |
          mkdir -p ~/.ssh
          echo "${{ secrets.DEPLOY_SSH_KEY }}" > ~/.ssh/id_ed25519
          chmod 600 ~/.ssh/id_ed25519

      - name: Deploy Orbita App
        env:
          APP_SECRET: ${{ secrets.APP_SECRET }}
          DB_PASSWORD: ${{ secrets.DB_PASSWORD }}
        run: konvey -c ./orbita-app.json --ci
```

For full Konvey options (multi-server rolling deploys, Cloudflare DNS/SSL automation, and sidecar workers), see the **[Konvey Documentation](https://k-wrk.github.io/Konvey/)**.
