# Authentication & Policies (`ob:auth`)

> Looking for the shortest path to a working login? See [Authentication](../guides/authentication.md).

## Introduction

Authentication ("who is this user?") and Authorization ("is this user allowed to perform this action?") are the foundation of almost every web application and API. **Orbita's `ob:auth` module** gives you both out of the box in a single cohesive API:

- **Signed Session Cookies (HMAC-SHA256)** for browser-based fullstack web applications (`--web`).
- **Stateless JWT Bearer Tokens (HS256)** for JSON REST APIs, mobile clients, and SPAs (`--api`).
- **Declarative Gates & Policies** (inspired by Laravel Gates and Symfony Voters) so authorization rules stay clean, centralized, and reusable across Web routes, APIs, and CLI commands.

You can even scaffold a complete authentication module (model, login/register routes, middleware, and policies) in one command:

```bash
ob g auth
```

---

## Secret Management (`APP_SECRET`)

Both signed session cookies and HS256 JWTs rely on your application's cryptographic secret, configured via the `APP_SECRET` environment variable (or `[app].secret` in `config.toml`).

- **In Development (`APP_ENV != "production"`)**: If `APP_SECRET` is omitted, Orbita generates a local development key in `storage/.app_secret` so you can start coding immediately.
- **In Production (`APP_ENV=production`)**: Orbita **strictly enforces** that `APP_SECRET` is set and has at least 32 characters. An app that loads `ob:auth` does not start without it, and there is no fallback key. Apps that never load `ob:auth` need no secret. Generate a strong 256-bit secret before deploying:

```bash
export APP_SECRET="$(openssl rand -hex 32)"
```

---

## Browser Session Authentication (Signed Cookies)

For server-rendered web applications, signed HTTP-only cookies are the safest and simplest authentication mechanism. Orbita signs the session payload with **HMAC-SHA256**, verifies the signature on every request in constant time, and rejects any tampered or expired cookie automatically.

### 1. Logging In (Setting the Session Cookie)

```lua
-- src/apps/auth/routes/login.tyl
local auth   = require("ob:auth")
local crypto = require("ob:crypto")
local Users  = require("@auth/model")

return {
    load = function(ctx)
        return { title = "Sign In", error = nil }
    end,

    action = function(ctx)
        local data, errs = ctx:validate({
            email    = "required|email",
            password = "required|string|min:6",
        })
        if errs then
            return { title = "Sign In", error = "Please enter a valid email and password." }
        end

        local user = Users:where({ email = data.email }):first()
        if not user or not crypto.verify_password(data.password, user.password_hash) then
            return { title = "Sign In", error = "Invalid email or password." }
        end

        -- Sign and set an HttpOnly session cookie valid for 7 days
        local signed = auth.sign_cookie({
            sub   = user.id,
            email = user.email,
            role  = user.role,
        }, { ttl = "7d" })

        ctx:set_cookie("ob_session", signed, {
            http_only = true,
            same_site = "Lax",
            path      = "/",
        })

        ctx:flash("success", "Welcome back, " .. user.name .. "!")
        return ctx:redirect("/")
    end,
}
```

### 2. Loading `ctx.user` in a Global Middleware

Attach a lightweight middleware in `src/app.tyl` that reads and verifies the cookie once per request, attaching `ctx.user` so every downstream route and `.html` template knows who is signed in:

```lua
-- src/apps/auth/middleware.tyl
local auth  = require("ob:auth")
local Users = require("@auth/model")

return function(ctx, next)
    local raw = ctx:cookie("ob_session")
    if raw then
        local payload = auth.verify_cookie(raw)
        if payload and payload.sub then
            ctx.user = Users:find(payload.sub)
        end
    end
    return next()
end
```

### 3. Logging Out

To log a user out, expire the session cookie and redirect to the homepage or login screen:

```lua
app:post("/logout", function(ctx)
    ctx:set_cookie("ob_session", "", {
        http_only = true,
        path      = "/",
        max_age   = 0,
    })
    ctx:flash("info", "You have been signed out.")
    return ctx:redirect("/login")
end)
```

---

## Stateless API Authentication (HS256 JWT)

For JSON REST APIs (`ob init --api`), mobile apps, and CLI clients, issue signed **HS256 JSON Web Tokens** using `auth.jwt_sign` and verify them with `auth.jwt_verify`:

### Issuing a Token

```lua
app:post("/api/v1/auth/token", function(ctx)
    local data, errs = ctx:validate({
        email    = "required|email",
        password = "required|string",
    })
    if errs then
        return ctx:json({ error = "Validation failed", fields = errs }, 422)
    end

    local user = Users:where({ email = data.email }):first()
    if not user or not crypto.verify_password(data.password, user.password_hash) then
        return ctx:json({ error = "Invalid credentials" }, 401)
    end

    local token = auth.jwt_sign({
        sub   = user.id,
        email = user.email,
        role  = user.role,
    }, { ttl = "24h" })

    return ctx:json({
        access_token = token,
        token_type   = "Bearer",
        expires_in   = 86400,
    })
end)
```

### Protecting API Routes with a Bearer Middleware

```lua
local function require_jwt(ctx, next)
    -- Header names are lower-case keys of `ctx.headers`.
    local header = ctx.headers["authorization"] or ""
    local token = header:match("^Bearer%s+(.+)$")
    if not token then
        return ctx:problem(401, "Send Authorization: Bearer <token>", { code = "missing_token" })
    end

    local claims, err = auth.jwt_verify(token)
    if not claims then
        return ctx:problem(401, "Invalid or expired token", { code = "invalid_token" })
    end

    ctx.user = claims
    return next()
end
```

---

## Authorization: Gates & Policies

Knowing *who* a user is (authentication) is only half the story. You also need to verify *what* they are allowed to do — for example, only an issue's author or an `admin` should be allowed to edit or delete it.

Instead of scattering `if ctx.user.role == "admin" or ctx.user.id == issue.author_id` checks across every route, define named abilities once with **`auth.define(ability, fn)`**:

```lua
-- src/apps/issues/policy.tyl
local auth = require("ob:auth")

auth.define("issues.create", function(user)
    return user ~= nil
end)

auth.define("issues.update", function(user, issue)
    if not user or not issue then
        return false
    end
    return user.role == "admin" or user.id == issue.author_id
end)

auth.define("issues.delete", function(user, issue)
    return user ~= nil and user.role == "admin"
end)
```

### Checking Abilities with `auth.can()` and `auth.authorize()`

- **`auth.can(user, ability, resource?)`** returns a boolean (`true` / `false`) — ideal for conditionally showing buttons in templates or branching logic in services.
- **`auth.authorize(user, ability, resource?)`** returns `true` if allowed, or raises a structured authorization error (`403 Forbidden`) if denied — ideal as a guard at the top of `action(ctx)` or API handlers.

```lua
-- Inside a route handler
if not auth.can(ctx.user, "issues.update", issue) then
    return ctx:json({ error = "Forbidden: you cannot edit this issue" }, 403)
end

-- Or using auth.authorize()
local ok, err = pcall(auth.authorize, ctx.user, "issues.delete", issue)
if not ok then
    return ctx:json({ error = err }, 403)
end
```

In your `.html` template, pass permission flags computed in `load(ctx)` so your view stays purely presentational:

```lua
-- In load(ctx)
return {
    issue    = issue,
    can_edit = auth.can(ctx.user, "issues.update", issue),
}
```

```html
@if (can_edit) {
  <a href="/issues/{{ issue.id }}/edit" class="btn-secondary">Edit Issue</a>
}
```

---

## Testing Authenticated Routes

Because `auth.jwt_sign` and `auth.sign_cookie` are pure functions, testing protected endpoints in `ob test` requires zero mocking:

```lua
local auth = require("ob:auth")
local create_app = require("@src/app")

test("GET /api/v1/me returns current user with valid JWT", function()
    local app = create_app()
    local token = auth.jwt_sign({ sub = 1, email = "ada@orbita.dev", role = "admin" })

    local res = app:test_request("GET", "/api/v1/me", {
        headers = { Authorization = "Bearer " .. token },
    })

    expect(res.status):to_be(200)
end)
```
