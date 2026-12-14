# Security & CSRF

## Introduction

Security shouldn't require bolting together a dozen third-party plugins and hoping they interact correctly. **Orbita** ships with battle-tested security primitives built directly into its Rust core: **CSRF protection**, **Security Headers**, **CORS**, **Rate Limiting**, **Argon2id password hashing**, **HMAC-SHA256 signed cookies**, **HS256 JWTs**, and **automatic XSS escaping** in `.html` templates.

This guide explains how each defense works, how to wire them together in your application, and what to double-check before deploying to production.

---

## The Recommended Security Stack

In `src/app.tyl`, register Orbita's built-in security middlewares **before** mounting any routes. Because middlewares run in registration order, placing security layers at the top guarantees that abusive, cross-origin, or forged requests are rejected before your handlers or database ever run.

```lua
-- src/app.tyl
local router = require("ob:router")

local function create_app()
    local app = router.new()

    -- 1. Hardened HTTP headers on every response
    app:use(router.security_headers())

    -- 2. CORS (if you serve cross-origin API clients)
    app:use(router.cors({
        origins = { "https://app.example.com" },
        methods = { "GET", "POST", "PUT", "PATCH", "DELETE" },
        headers = { "Content-Type", "Authorization" },
    }))

    -- 3. Rate limiting (protects against brute-force & scraping)
    app:use(router.rate_limit({
        max = 120,
        window = "1m",
    }))

    -- 4. CSRF protection for browser form submissions
    app:use(router.csrf({
        exempt = { "/api/", "/webhooks/" },
    }))

    app:static("/public", "public")
    app:mount_dir("src/apps/main/routes")
    return app
end

return create_app
```

---

## Cross-Site Request Forgery (CSRF) Protection

Cross-Site Request Forgery is an attack where a malicious third-party website tricks an authenticated user's browser into submitting a state-changing request (like changing an email address or transferring funds) to your application, automatically piggybacking on the user's session cookie.

### How Orbita's CSRF Middleware Works
When `router.csrf()` is enabled:

1. On safe requests (`GET`, `HEAD`, `OPTIONS`), Orbita ensures the browser has a cryptographically random CSRF token cookie and exposes that token on `ctx.csrf_token`.
2. On state-changing requests (`POST`, `PUT`, `PATCH`, `DELETE`), Orbita verifies that the submitted token matches the cookie using a **constant-time comparison** (preventing timing attacks).
3. If the token is missing or invalid, Orbita immediately aborts the request with **`403 Forbidden`**.

Two requests are exempt from the check:

- **Stateless requests** — those carrying an `Authorization: Bearer …` header.
  There is no session cookie for a cross-site attacker to ride on, and a browser
  cannot attach `Authorization` to a cross-origin request without a CORS
  preflight.
- **Explicitly exempt paths** — `router.csrf({ exempt = { "/api/", "/webhooks/" } })`.

!!! warning "JSON requests need the token too"
    Earlier versions skipped the CSRF check for any request whose
    `Content-Type` contained `application/json`. The content type is chosen by
    the client, and `text/plain; application/json` is still a CORS-*simple*
    request that needs no preflight — so the whole defence could be skipped.
    The token is now required for JSON requests as well; use `Authorization:
    Bearer` or `exempt` for stateless endpoints.

### Including the Token in HTML Forms
Inside every `<form method="POST">` in your `.html` templates (also `enctype="multipart/form-data"`), add a hidden `_csrf` input:

```html
<form method="POST" action="/issues/create">
  <input type="hidden" name="_csrf" value="{{ ctx.csrf_token }}" />
  <input type="text" name="title" required />
  <button type="submit">Create Issue</button>
</form>
```

### Including the Token in Island / `fetch()` Requests
If a client-side Island sends a `POST` / `DELETE` request via `fetch()`, pass the token in the `X-CSRF-Token` header:

```lua
-- Inside a client Island or inline script
fetch("/issues/42/close", {
    method = "POST",
    headers = {
        ["X-CSRF-Token"] = csrfToken,
        ["Content-Type"] = "application/json",
    },
})
```

### Exempting Stateless API & Webhook Routes
Stateless API routes authenticated via `Authorization: Bearer <jwt>` headers (rather than browser cookies) are not vulnerable to CSRF, and third-party webhooks (Stripe, GitHub) cannot know your CSRF token. Exempt those prefixes cleanly:

```lua
app:use(router.csrf({
    exempt = { "/api/", "/webhooks/" },
}))
```

---

## Automatic XSS Protection in Templates

Cross-Site Scripting (XSS) occurs when untrusted user input is injected into HTML without escaping, allowing an attacker to execute arbitrary JavaScript in other users' browsers.

Orbita's `.html` template engine **HTML-escapes all `{{ ... }}` interpolations by default**:

```html
<!-- If user.bio is '<script>alert(1)</script>', Orbita safely renders: -->
<!-- &lt;script&gt;alert(1)&lt;/script&gt; -->
<p>{{ user.bio }}</p>
```

Only when you explicitly need to render trusted, pre-sanitized HTML (such as Markdown converted by your own backend) should you use raw output `{{{ ... }}}`:

```html
<!-- Only use triple braces for trusted/sanitized HTML! -->
<article class="prose">{{{ post.rendered_html }}}</article>
```

!!! warning "Never Use `{{{ ... }}}` on Raw User Input"
    Always sanitize untrusted HTML on the server before rendering it with triple braces, or render plain text with standard `{{ ... }}` interpolation.

---

## Security Headers (`router.security_headers()`)

Registering `router.security_headers()` automatically attaches industry-standard defensive headers to every HTTP response:

| Header | Default Value | Protection |
| :--- | :--- | :--- |
| `X-Content-Type-Options` | `nosniff` | Stops browsers from MIME-sniffing uploads as executable scripts. |
| `X-Frame-Options` | `DENY` | Prevents clickjacking by blocking your site from being embedded in `<iframe>`s. |
| `Referrer-Policy` | `strict-origin-when-cross-origin` | Prevents leaking sensitive URL paths/tokens to external sites. |
| `X-XSS-Protection` | `0` | Disables legacy broken browser XSS filters in favor of CSP. |

---

## CORS (`router.cors()`)

| Option | Type | Meaning |
| :--- | :--- | :--- |
| `origins` | list of strings | Allowlist. The request `Origin` is echoed back **only if listed**; otherwise no CORS header is sent. |
| `origin` | string | A single static origin (default `"*"`). |
| `methods`, `headers` | string or list | Allowed methods / request headers. |
| `credentials` | boolean | Sends `Access-Control-Allow-Credentials`. Cannot be combined with `*`. |
| `path_prefix` | string | Only apply CORS under this prefix (e.g. `"/api"`). |

Responses carry `Vary: Origin`. **Unknown options raise an error**, so a misspelt option can never silently widen access.

---

## Rate Limiting (`router.rate_limit()`)

Rate limiting protects login forms, password resets, and public APIs from brute-force attacks and runaway scrapers. Orbita includes a lock-free sliding-window rate limiter right in the router:

```lua
-- Global limit: 120 requests per minute per client IP
app:use(router.rate_limit({
    max = 120,
    window = "1m",
}))
```

When a client exceeds the limit, Orbita responds immediately with **`429 Too Many Requests`** and a `Retry-After` header.

The limiter identifies a client by the **socket peer address**. `X-Forwarded-For` is a header the client controls, so it is ignored unless you opt in:

```lua
-- ONLY behind a reverse proxy you control (Nginx, Caddy, Cloudflare...)
app:use(router.rate_limit({ max = 120, window = "1m", trust_proxy = true }))
```

!!! warning "Reverse Proxy Client IPs"
    Without `trust_proxy = true`, every request behind a proxy appears to come from the proxy's address and shares one bucket. With it, make sure the proxy overwrites (not appends to) `X-Forwarded-For`; otherwise a client can forge its identity. Configure limits at the edge as well, for defense-in-depth.

### Cluster-Wide Rate Limiting (Redis)

The default store is in memory per instance. When running multiple `ob` instances or workers behind
a load balancer, pass `store = "redis"` to share counters atomically across the cluster:

```lua
app:use(router.rate_limit({
    max         = 120,
    window      = "1m",
    store       = "redis",
    redis_url   = env.get("REDIS_URL"), -- optional: falls back to [cache].redis_url / REDIS_URL
    prefix      = "rl:api:",            -- optional key prefix
    on_error    = "allow",              -- "allow" (fail open) or "deny" (fail closed -> 503)
    trust_proxy = true,
}))
```

`on_error` controls what happens if Redis is unreachable: `"allow"` (default) lets requests through
with a warning log, while `"deny"` fails closed with `503 Service Unavailable`.

---

## Password Hashing (Argon2id)

Never store plaintext passwords — and never hash passwords with fast algorithms like SHA-256 or MD5. Orbita's `ob:crypto` module ships with **Argon2id** (the winner of the Password Hashing Competition and the current OWASP recommendation):

```lua
local crypto = require("ob:crypto")

-- Registration: automatically generates a unique random salt per password
local hash = crypto.hash_password(plain_password)
Users:create({ email = email, password_hash = hash })

-- Login: constant-time verification
local ok = crypto.verify_password(plain_password, user.password_hash)
if not ok then
    return ctx:json({ error = "Invalid credentials" }, 401)
end
```

---

## SQL Injection Prevention

Orbita's `ob:db` Query Builder uses **parameterized prepared statements** (`?` for SQLite/MySQL, automatically rewritten to `$1, $2, ...` for PostgreSQL) for every value, and strictly validates every table and column identifier (`validate_ident` / `validate_col_ref`) before constructing SQL.

```lua
-- SAFE: values are always bound as SQL parameters
local user = Users:where({ email = input_email }):first()

-- SAFE: raw SQL with explicit parameter array
local rows = conn:query("SELECT * FROM issues WHERE status = ? AND author_id = ?", { "open", 42 })
```

!!! warning "Never Concatenate User Input into Raw SQL"
    If you use `conn:query(sql, params)` directly, always pass dynamic values in the `params` array — never concatenate strings with `..` inside a SQL string.

---

## Production Security Checklist

Every project created with `ob init` includes a `DEPLOY.md` with this checklist. Before launching your Orbita app to production, verify these items:

1. **Set `APP_ENV=production`** — Disables `/__orbita/debug`, live reload, and detailed Ignition error pages so stack traces and source code never leak to visitors.
2. **Set a strong `APP_SECRET`** (at least 32 random bytes, e.g. `openssl rand -hex 32`) — Orbita **refuses to sign JWTs or cookies with a fallback key** when `APP_ENV=production`.
3. **Terminate TLS (HTTPS) at Nginx / Caddy** — Always serve production traffic over HTTPS and set `secure = true`, `http_only = true`, `same_site = "Lax"` on session cookies.
4. **Apply least-privilege permissions** — If running via `ob run`, pass only the permissions your app needs (`--allow-read=storage --allow-write=storage --allow-net=0.0.0.0:8080`) or bake them into `ob build --compile`.
5. **Keep `config.toml` secrets out of Git** — Store database passwords, SMTP credentials, and `APP_SECRET` in environment variables, never committed to source control.
6. **Check redirects, cookies and fetches** — Cookies are `Secure` by default (except on loopback); `ctx:redirect()` accepts only relative paths unless you pass `allow_external = true`; `http.fetch` refuses loopback, private and cloud-metadata addresses.
7. **Review `ob:auth` Policies & Gates** — Check authorization on every mutation (`auth.authorize(...)`), not just authentication. See **[Authentication & Policies](../stdlib/auth.md)**.
