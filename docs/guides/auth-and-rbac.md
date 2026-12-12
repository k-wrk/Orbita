# Authentication, Sessions, API Keys & RBAC

Complex applications typically need **two authentication planes**:
1. **Browser users** — Argon2id passwords + opaque `HttpOnly` session cookies + CSRF protection.
2. **Service-to-service / Partner APIs** — Bearer API keys hashed with SHA-256 + strict rate limits.

Orbita provides `ob:crypto` (Argon2id + SHA-256 + CSPRNG), `ctx:set_cookie`, `router.csrf()`, and `router.rate_limit()` natively.

---

## 1. Password Hashing & Session Store

Never store plaintext passwords or raw session tokens. Store Argon2id password hashes and SHA-256 hashes of random session tokens:

```lua
-- src/apps/auth/service.tyl
local db_mod = require("ob:db")
local crypto = require("ob:crypto")

local conn = db_mod.default()

local Users = conn:table("users", {
    id            = db_mod.integer():primary_key():auto_increment(),
    email         = db_mod.text():not_null():unique(),
    password_hash = db_mod.text():not_null(),
    role          = db_mod.text():not_null():default("member"),
})

local Sessions = conn:table("sessions", {
    id         = db_mod.integer():primary_key():auto_increment(),
    user_id    = db_mod.integer():not_null():references("users", "id"),
    token_hash = db_mod.text():not_null():unique(),
    expires_at = db_mod.integer():not_null(),
})

conn:create_tables(Users, Sessions)

local AuthService = {}

function AuthService.register(email: string, password: string, role: string?)
    local hash = crypto.hash_password(password) -- Argon2id with CSPRNG salt
    return Users:create({
        email         = email,
        password_hash = hash,
        role          = role or "member",
    })
end

function AuthService.authenticate(email: string, password: string)
    local user = Users:find_by({ email = email })
    if not user then return nil end
    if not crypto.verify_password(password, user.password_hash) then
        return nil
    end

    local raw_token = crypto.random_hex(32) -- 256-bit cryptographically secure token
    Sessions:create({
        user_id    = user.id,
        token_hash = crypto.sha256(raw_token),
        expires_at = os.time() + (7 * 86400),
    })
    return user, raw_token
end

function AuthService.resolve_session(raw_token: string)
    if not raw_token or #raw_token < 32 then return nil end
    local sess = Sessions:find_by({ token_hash = crypto.sha256(raw_token) })
    if not sess or sess.expires_at < os.time() then return nil end
    return Users:find(sess.user_id)
end

return AuthService
```

---

## 2. Authentication & RBAC Middlewares

Attach the authenticated user to `ctx.user` once in a middleware, then enforce role-based access cleanly on any route or route group:

```lua
-- src/shared/auth_middleware.tyl
local AuthService = require("apps/auth/service")
local crypto      = require("ob:crypto")

local AuthMW = {}

-- Populates ctx.user from session cookie (does not block public routes)
function AuthMW.load_session()
    return function(ctx, next)
        local sid = ctx.cookies["ob_session"]
        if sid then
            ctx.user = AuthService.resolve_session(sid)
        end
        return next()
    end
end

-- Guards routes requiring a specific role (e.g. "admin", "editor")
function AuthMW.require_role(allowed_roles: { [string]: boolean }, path_prefix: string)
    return function(ctx, next)
        if ctx.path:sub(1, #path_prefix) ~= path_prefix then
            return next()
        end
        if not ctx.user then
            if ctx.path:sub(1, 5) == "/api/" then
                return ctx:json({ error = "authentication required" }, 401)
            end
            return ctx:redirect("/auth/login", 302)
        end
        if not allowed_roles[ctx.user.role] then
            if ctx.path:sub(1, 5) == "/api/" then
                return ctx:json({ error = "forbidden" }, 403)
            end
            return ctx:status(403, "Forbidden")
        end
        return next()
    end
end

-- Partner / Machine-to-Machine Bearer API Key guard
function AuthMW.require_api_key(valid_sha256_hashes: { [string]: string }, path_prefix: string)
    return function(ctx, next)
        if ctx.path:sub(1, #path_prefix) ~= path_prefix then
            return next()
        end
        local auth = ctx.headers["authorization"] or ""
        local token = auth:match("^Bearer%s+(.+)$")
        if not token then
            return ctx:json({ error = "missing bearer token" }, 401)
        end
        local partner = valid_sha256_hashes[crypto.sha256(token)]
        if not partner then
            return ctx:json({ error = "invalid api key" }, 401)
        end
        ctx.partner = partner
        return next()
    end
end

return AuthMW
```

---

## 3. Setting Secure Cookies on Login

```lua
-- Inside POST /auth/login action
local user, token = AuthService.authenticate(data.email, data.password)
if not user then
    return { errors = { email = "Invalid credentials" } }
end

ctx:set_cookie("ob_session", token, {
    http_only = true,
    same_site = "Lax",
    secure    = require("ob:env").get("APP_ENV") == "production",
    max_age   = 7 * 86400,
    path      = "/",
})
return ctx:redirect("/dashboard", 303)
```

---

## Security Checklist for Production

- Always enable `router.security_headers({ hsts = true })` behind HTTPS.
- Protect browser form mutations with `router.csrf()` and include `<input type="hidden" name="_csrf" :value="csrf_token" />`.
- Apply `router.rate_limit({ max = 15, window = 60, path_prefix = "/auth" })` to block credential stuffing.
  The limit is keyed on the **socket peer**, so a forged `X-Forwarded-For` cannot
  bypass it. Behind a reverse proxy, add `trust_proxy = true` so the forwarded
  address is used instead.
- Set `APP_ENV=production` so internal stack traces are logged to `stderr` instead of returned to clients.
