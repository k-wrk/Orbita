# `ob:auth` & `ob:i18n`

Built-in modules for **JWT (HS256)**, **HMAC-signed cookies**, **Laravel/Symfony-style Policies & Gates**, and **lightweight localization (`ob:i18n`)**.

---

## `ob:auth`

```lua
local auth = require("ob:auth")
```

### JWT (HS256)

Sign and verify compact JWT tokens. If `secret` is omitted, Orbita reads `APP_SECRET` from the environment:

```lua
local token = auth.jwt_sign({ sub = 42, role = "admin" }, nil, { ttl = 3600 })

local payload, err = auth.jwt_verify(token)
if payload then
    print("User ID:", payload.sub, "Role:", payload.role)
else
    print("Rejected:", err)
end
```

### Signed Cookie Values

Tamper-proof HMAC-SHA256 signing for session IDs or cookie payloads:

```lua
local signed = auth.sign_value("sid_abc123")
local original = auth.verify_value(signed) -- "sid_abc123" (or nil if tampered)
```

### Policies & Gates (Authorization)

Define reusable authorization rules (like Laravel Gates / Symfony Voters):

```lua
auth.define("edit-post", function(user, post)
    return user ~= nil and (user.role == "admin" or user.id == post.author_id)
end)

if auth.can(ctx.user, "edit-post", post) then
    -- allowed
end

-- Or assert directly (throws "403 Forbidden: ..." on failure):
auth.authorize(ctx.user, "edit-post", post)
```

### Auth Scaffolding (`ob g auth`)

Generate a complete Auth app (`Users` model, Argon2id login/register/logout routes, and signed cookie session middleware) in one command:

```bash
ob g auth
```

---

## `ob:i18n` (Localization)

```lua
local i18n = require("ob:i18n")
```

Place translation catalogs in `locales/<lang>.toml` (or `.json`), e.g. `locales/pt-BR.toml`:

```toml
welcome = "Olá, :name!"

[errors]
required = "O campo :field é obrigatório."
```

Use in Lua routes or templates:

```lua
i18n.set_locale("pt-BR")
print(i18n.t("welcome", { name = "Ada" }))              -- Olá, Ada!
print(i18n.t("errors.required", { field = "email" }))   -- O campo email é obrigatório.

-- Or load translations inline:
i18n.load("en", { welcome = "Hello, :name!" })
print(i18n.t("welcome", { name = "Ada" }, "en"))        -- Hello, Ada!
```

---

## Session Cookies vs Bearer JWTs: When to Use Which?

| Scenario | Recommended Strategy |
| :--- | :--- |
| **Fullstack Web App (`--web`)** | **Signed `HttpOnly` session cookies** (`auth.sign_value(sid)` + `ob:cache` or DB sessions) + `router.csrf()`. Immune to XSS token theft via `localStorage`. |
| **JSON REST API / Mobile (`--api`)** | **HS256 Bearer JWT** (`auth.jwt_sign` / `auth.jwt_verify`) with short `ttl` (e.g. `3600`s) and `Authorization: Bearer <token>` middleware. |

### Production Secret Enforcement

When `APP_ENV=production` is set, `ob:auth` **requires** `APP_SECRET` to be present in the environment and refuses to fall back to the development secret. Generate a 64-character hex secret with:

```bash
ob eval 'print(require("ob:crypto").random_hex(32))'
```

### Structuring RBAC Policies Cleanly

Keep authorization rules in a dedicated `src/apps/<domain>/policy.tyl` (or `middleware.tyl`) loaded at startup:

```lua
local auth = require("ob:auth")

auth.define("manage-issue", function(user, issue)
    return user ~= nil and (user.role == "admin" or user.id == issue.author_id)
end)

-- In a route handler:
if not auth.can(ctx.user, "manage-issue", issue) then
    return ctx:json({ error = "Forbidden" }, 403)
end
```

**See also:** [Security Deep Dive](../fullstack/security.md) · [REST API Tutorial](../guides/rest-api-tutorial.md)
