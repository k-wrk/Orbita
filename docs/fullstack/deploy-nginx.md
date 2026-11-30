# Deploy with Nginx (Production)

Because Orbita compiles your entire app (code, `.html` templates, and `public/` assets) into a **single standalone binary**, deploying to a Linux VPS behind **Nginx** takes only a few minutes — with no Node.js, Lua, or runtime installation on the server.

```text
Internet (HTTPS / HTTP/2)
        │
        ▼
   Nginx (:80 / :443)   ← TLS termination, reverse proxy, optional edge cache
        │  HTTP/1.1 Keep-Alive
        ▼
  Orbita Binary (127.0.0.1:3000)  ← APP_ENV=production + SQLite
```

---

## Step 1: Compile the Standalone Binary

Make sure `ob.toml` embeds your templates, routes, and static assets:

```toml
[embed]
include = ["src/**", "public/**", "migrations/**"]
```

Build a production binary with only the permissions your app needs:

```bash
ob build src/main.tyl --compile \
  --allow-net=127.0.0.1:3000 \
  --allow-read=/var/lib/my-app \
  --allow-write=/var/lib/my-app \
  --allow-env \
  -o dist/my-app
```

Copy the binary to your server (for example `/opt/my-app/my-app`) and create a dedicated user and data directory:

```bash
sudo useradd --system --no-create-home --shell /usr/sbin/nologin orbita
sudo mkdir -p /opt/my-app /var/lib/my-app
sudo cp dist/my-app /opt/my-app/my-app
sudo chmod +x /opt/my-app/my-app
sudo chown -R orbita:orbita /opt/my-app /var/lib/my-app
```

---

## Step 2: Run Orbita as a `systemd` Service

Create `/etc/systemd/system/my-app.service` using 12-Factor environment variables (`APP_ENV`, `HOST`, `PORT`, `ORBITA_DB`):

```ini
[Unit]
Description=Orbita Web App (my-app)
After=network.target

[Service]
Type=simple
User=orbita
Group=orbita
WorkingDirectory=/opt/my-app
ExecStart=/opt/my-app/my-app
Restart=always
RestartSec=3

# Graceful shutdown (Hyper drains in-flight requests on SIGINT)
KillSignal=SIGINT
TimeoutStopSec=15

# 12-Factor runtime configuration
Environment="APP_ENV=production"
Environment="HOST=127.0.0.1"
Environment="PORT=3000"
Environment="ORBITA_DB=/var/lib/my-app/app.db"

# Hardening
NoNewPrivileges=true
PrivateTmp=true
ProtectSystem=strict
ReadWritePaths=/var/lib/my-app

[Install]
WantedBy=multi-user.target
```

Enable and start the service:

```bash
sudo systemctl daemon-reload
sudo systemctl enable --now my-app
sudo systemctl status my-app
```

Verify locally on the server:

```bash
curl -I http://127.0.0.1:3000
```

---

## Step 3: Configure Nginx Reverse Proxy

Create `/etc/nginx/sites-available/my-app`:

```nginx
upstream orbita_app {
    server 127.0.0.1:3000;
    keepalive 32;
}

server {
    listen 80;
    listen [::]:80;
    server_name example.com www.example.com;

    # Match Orbita's default max_body_size (10 MiB)
    client_max_body_size 10M;

    # Optional: proxy cache headers & static asset pass-through
    location /public/ {
        proxy_pass http://orbita_app;
        proxy_http_version 1.1;
        proxy_set_header Connection "";
        proxy_set_header Host $host;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;

        # Orbita already sends ETag + Cache-Control (immutable for ?v= hashes)
        expires off;
    }

    location / {
        proxy_pass http://orbita_app;
        proxy_http_version 1.1;
        proxy_set_header Connection "";
        proxy_set_header Host $host;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;

        proxy_read_timeout 60s;
        proxy_send_timeout 60s;
    }
}
```

Enable the site, test the config, and reload Nginx:

```bash
sudo ln -s /etc/nginx/sites-available/my-app /etc/nginx/sites-enabled/my-app
sudo nginx -t
sudo systemctl reload nginx
```

> **Why `proxy_http_version 1.1` + `Connection ""`?**
> Orbita's Hyper server supports persistent HTTP/1.1 Keep-Alive connections. Keeping a pool (`keepalive 32`) eliminates TCP handshake overhead between Nginx and your Orbita binary.

---

## Step 4: Enable HTTPS with Let's Encrypt (Certbot)

Install Certbot and issue a free TLS certificate with automatic HTTP → HTTPS redirection and HTTP/2:

```bash
sudo apt install certbot python3-certbot-nginx
sudo certbot --nginx -d example.com -d www.example.com
```

Verify auto-renewal:

```bash
sudo certbot renew --dry-run
```

---

## Step 5: Optional Edge Caching in Nginx

Orbita's [Three-Layer Caching](../stdlib/cache.md) already caches compiled `.html` templates, sends `ETag` / `304 Not Modified`, and marks versioned `{{ asset('...') }}` URLs as `public, max-age=31536000, immutable`.

If you have high-traffic public assets or public pages and want Nginx itself to cache responses on disk:

```nginx
# Inside /etc/nginx/nginx.conf (http {} block):
proxy_cache_path /var/cache/nginx/orbita levels=1:2 keys_zone=orbita_cache:20m max_size=500m inactive=7d use_temp_path=off;
```

Then enable it inside `location /public/`:

```nginx
location /public/ {
    proxy_pass http://orbita_app;
    proxy_http_version 1.1;
    proxy_set_header Connection "";
    proxy_cache orbita_cache;
    proxy_cache_valid 200 30d;
    proxy_cache_use_stale error timeout updating;
    add_header X-Cache-Status $upstream_cache_status;
}
```

---

## Updating Your App in Production

When deploying a new release:

```bash
# 1. Back up SQLite safely (online backup)
sqlite3 /var/lib/my-app/app.db ".backup '/var/lib/my-app/app.db.bak'"

# 2. Replace binary atomically
sudo cp dist/my-app /opt/my-app/my-app.new
sudo chmod +x /opt/my-app/my-app.new
sudo mv /opt/my-app/my-app.new /opt/my-app/my-app

# 3. Restart service (Hyper drains active requests cleanly on SIGINT)
sudo systemctl restart my-app

# 4. Inspect logs
journalctl -u my-app -f
```
