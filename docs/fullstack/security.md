# Security Deep Dive

Security in Orbita starts at the **runtime sandbox** and extends all the way through HTTP headers, CSRF protection, Argon2id password hashing, signed cookies, JWT verification, and parameterized SQL.

---

## 1. Principle of Least Privilege (`--allow-*`)

By default, TypeLua scripts have **zero access** to the filesystem, network, environment variables, or subprocesses. In production, scope permissions tightly when compiling your standalone binary:

```bash
ob build src/main.tyl --compile \
  --allow-net=127.0.0.1:3000 \
  --allow-read=/var/lib/my-app \
  --allow-write=/var/lib/my-app \
  --allow-env=APP_ENV,APP_SECRET,HOST,PORT,ORBITA_DB \
  -o dist/my-app
```

Even if a third-party package attempts to shell out (`ob:process.exec`) or read `/etc/passwd`, Orbita blocks it at the Rust boundary.

---

## 2. Production Mode (`APP_ENV=production` & `APP_SECRET`)

Always set both environment variables in production:

```bash
APP_ENV=production
APP_SECRET="<at-least-32-random-bytes-from-ob-crypto-random-hex>"
```

When `APP_ENV=production` is active:
- **Stack traces are hidden**: `500 Internal Server Error` responses never leak internal file paths or Lua tracebacks.
- **Dev Profiler is disabled**: `/__orbita/debug` is completely unreachable.
- **`APP_SECRET` is enforced**: `ob:auth` (`jwt_sign`, `jwt_verify`, `sign_value`, `verify_value`) refuses to fall back to the development secret and fails fast if `APP_SECRET` is missing.

Generate a strong production secret with Orbita itself:

```bash
ob eval 'print(require("ob:crypto").random_hex(32))'
```

---

## 3. Built-in Security Middlewares

Wire these middlewares at the top of your router in `src/app.tyl`:

```lua
local router = require("ob:router")

local app = router.new()
    :use(router.security_headers())                        -- X-Content-Type-Options, X-Frame-Options, Referrer-Policy
    :use(router.rate_limit({ max = 120, window = 60 }))    -- Per-IP sliding window rate limiter
    :use(router.csrf())                                    -- Synchronizer token check for state-changing HTML forms
```

For JSON REST APIs (`--api`), use `router.cors({ origin = "https://app.example.com" })` instead of `router.csrf()` and authenticate requests with **Bearer JWTs** (`ob:auth`).

---

## 4. Password Hashing, Sessions & Authorization

- **Passwords**: Always use `crypto.hash_password(pw)` (**Argon2id** with random CSPRNG salt) and `crypto.verify_password(pw, hash)` (constant-time). Never store plain SHA-256 password hashes.
- **Session Cookies**: Sign session IDs with `auth.sign_value(sid)` and set `http_only = true`, `same_site = "Lax"` (and `secure = true` behind HTTPS).
- **Authorization (Policies / Gates)**: Centralize permission checks with `auth.define("ability", fn)` and enforce them with `auth.can(...)` or `auth.authorize(...)` so business rules are never duplicated across routes.

---

## 5. XSS & SQL Injection Protection

- **HTML Templates (`.html`)**: `{{ expr }}` and `:attr="expr"` **automatically HTML-escape** `&`, `<`, `>`, `"`, and `'`. Reserve `{{{ raw }}}` strictly for trusted/sanitized HTML (such as `html.island(...)` output).
- **Database (`ob:db`)**: Always use parameterized `?` placeholders (`:where("email", "=", email)` or `conn:query("SELECT * FROM users WHERE email = ?", { email })`). Orbita binds parameters safely on SQLite, PostgreSQL (`$1`), and MySQL — never concatenate user input into SQL strings.
- **HTTP Hardening**: Orbita's Hyper server enforces a **15-second header read timeout** (Slowloris protection) and a **10 MiB default body limit** (`413 Payload Too Large`).

---

## Production Security Checklist

- [ ] `APP_ENV=production` and a strong 64-char `APP_SECRET` set via environment variables
- [ ] `router.security_headers()` and `router.rate_limit(...)` enabled
- [ ] `router.csrf()` enabled on HTML form apps; strict `router.cors({ origin = "..." })` on APIs
- [ ] Passwords hashed with `crypto.hash_password` (Argon2id)
- [ ] Cookies configured with `http_only = true`, `same_site = "Lax"`, and HTTPS via [Nginx + Certbot](deploy-nginx.md)
- [ ] Binary compiled with minimal `--allow-*` permissions

---

**Previous:** [← Validation, Forms & Uploads](validation.md) · **Next:** [Deploy with Nginx →](deploy-nginx.md)
