# Authentication

This page is the shortest path to a working login for an API. It chooses for you: **bearer tokens
(JWT)** for APIs and mobile or service clients; **cookie sessions** for browser apps. Both are
covered in depth in [Auth, Sessions, API Keys & RBAC](auth-and-rbac.md) and the
[`ob:auth` reference](../stdlib/auth.md).

## Which one

| Your clients are | Use |
| :--- | :--- |
| Another service, a mobile app, a script | Bearer token (below) |
| A browser, server-rendered pages | Cookie session + `router.csrf()` ([guide](auth-and-rbac.md)) |
| Partners calling your API | API keys ([guide](auth-and-rbac.md)) |

## 1. Store passwords safely

```lua
local crypto = require("ob:crypto")

local hash = crypto.hash_password(password)             -- Argon2id; store this
local ok = crypto.verify_password(password, user.password_hash)
```

Never store the password. Old `ob_sha256$` hashes do not verify any more: the user must set a new
password, which `crypto.hash_password` stores as Argon2id (see [Deprecations](deprecations.md)).

## 2. Issue a token

```lua
local auth = require("ob:auth")

app:post("/api/v1/login", function(ctx)
    local body = ctx:json_body() or {}
    local user = Users:select():where("email", "=", body.email or ""):first()
    if not user or not crypto.verify_password(body.password or "", user.password_hash) then
        return ctx:problem(401, "Wrong email or password", { code = "bad_credentials" })
    end
    local token = auth.jwt_sign({ sub = user.id, role = user.role }, nil, { ttl = "1h" })
    return ctx:json({ token = token, token_type = "Bearer" })
end)
```

`ttl` takes seconds or a duration (`"15m"`, `"24h"`, `"7d"`). **Always set one**: a token without
`ttl` never expires. The signing secret is `APP_SECRET`; a development secret is generated for you
locally, and production must set its own, **at least 32 characters**. An app that loads `ob:auth`
does not start in production without it (the error says how to generate one), so a missing secret
shows up at boot, not at the first login. An app that never loads `ob:auth` needs no secret.

Do not pass the secret as a string in code (`auth.jwt_sign(payload, "...")`): it is committed with
the source and skips that check. `ob lint` warns about it (`W003`).

## 3. Require it

```lua
local function require_jwt(ctx, next)
    local token = (ctx.headers["authorization"] or ""):match("^Bearer%s+(.+)$")
    if not token then
        return ctx:problem(401, "Send Authorization: Bearer <token>", { code = "missing_token" })
    end
    local claims = auth.jwt_verify(token)
    if not claims then
        return ctx:problem(401, "Invalid or expired token", { code = "invalid_token" })
    end
    ctx.user = claims
    return next()
end

local app = router.new():use(require_jwt)
app:get("/api/v1/me", function(ctx) return ctx:json({ id = ctx.user.sub }) end)
```

Header names are lower-case keys of `ctx.headers`. Apply the middleware to a group of routes, not
to `/api/v1/login`.

## 4. Decide who may do what

```lua
auth.define("notes.delete", function(user, note)
    return user ~= nil and (user.role == "admin" or user.sub == note.owner_id)
end)

if not auth.can(ctx.user, "notes.delete", note) then
    return ctx:problem(403, "You may not delete this note")
end
```

Define each rule once, by name, and ask for it in routes. More in
[Authorization: Gates & Policies](../stdlib/auth.md).

## 5. Test it

A test calls the app with and without a token, so the rules are checked on every `ob test`:

```lua
test("a protected route needs a valid token", function()
    local app = create_app()
    expect(app:handle({ method = "GET", path = "/api/v1/me", headers = {} }).status).to_be(401)

    local token = auth.jwt_sign({ sub = "ana" }, nil, { ttl = "1h" })
    local res = app:handle({ method = "GET", path = "/api/v1/me",
        headers = { authorization = "Bearer " .. token } })
    expect(res.status).to_be(200)
end)
```

## Before you ship

- `APP_SECRET` is set from the environment, not committed.
- Every token has a `ttl`, and the login route has `router.rate_limit` on it.
- TLS ends in front of the app, so cookies are `Secure`.
- `DEPLOY.md` is ticked.
