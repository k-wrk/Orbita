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
