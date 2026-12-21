# Tutorial: Build a JSON REST API (`--api`)

In this step-by-step guide, you will build a production-ready **Storefront REST API** using `ob init --api` — featuring **HS256 JWT authentication**, **Policy/Gate authorization**, **cached catalog endpoints**, **atomic transactional checkout**, custom project commands (`ob run`), and fast in-process tests.

---

## Step 1: Scaffold the API Project

```bash
ob init storefront-api --api
cd storefront-api
```

Add clean path aliases in `ob.toml` so you never write `../../` imports:

```toml
[paths]
"@catalog" = "src/apps/catalog"
"@orders" = "src/apps/orders"
```

---

## Step 2: Migrations & Models

Create a migration with both `Up` and `Down` SQL (`ob g migration create_store_tables`):

```sql
-- +migrate Up
CREATE TABLE IF NOT EXISTS products (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    sku TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    price REAL NOT NULL DEFAULT 0,
    stock INTEGER NOT NULL DEFAULT 0,
    created_at TEXT DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE IF NOT EXISTS orders (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    product_id INTEGER NOT NULL REFERENCES products(id),
    customer_email TEXT NOT NULL,
    qty INTEGER NOT NULL DEFAULT 1,
    total REAL NOT NULL DEFAULT 0,
    created_at TEXT DEFAULT CURRENT_TIMESTAMP
);

-- +migrate Down
DROP TABLE IF EXISTS orders;
DROP TABLE IF EXISTS products;
```

Run `ob db migrate` (and test rollbacks anytime with `ob db rollback`).

!!! note "This SQL is for SQLite"
    A migration is plain SQL for your database, and `AUTOINCREMENT` is SQLite's. On **PostgreSQL** write
    `id BIGSERIAL PRIMARY KEY` (and `BIGINT` for `product_id` and `stock`, so the foreign key matches);
    on **MySQL** `id BIGINT PRIMARY KEY AUTO_INCREMENT`. The rest of the tutorial runs unchanged on all
    three (the checkout was checked on PostgreSQL 16). To get the right SQL for the configured
    database without writing it, generate the table from a model: `ob g model Product sku:string:required:unique
    name:string:required price:real stock:integer`.

Define `src/apps/catalog/model.tyl`:

```lua
local db = require("ob:db")
local conn = db.default()

local Products = conn:table("products", {
    id = db.integer():primary_key():auto_increment(),
    sku = db.text():not_null():unique(),
    name = db.text():not_null(),
    price = db.real():default(0),
    stock = db.integer():default(0),
    created_at = db.datetime():default_now(),
})

conn:create_tables(Products)
return Products
```

---

## Step 3: Bearer JWT Middleware & Admin Policies (`ob:auth`)

In `src/app.tyl`, attach a lightweight Bearer JWT middleware and expose a token endpoint:

```lua
local router = require("ob:router")
local auth = require("ob:auth")
local register_catalog = require("@catalog/routes")
local register_orders = require("@orders/routes")

local function bearer_auth()
    return function(ctx, next)
        local hdr = ctx.headers["authorization"]
        if hdr and string.sub(hdr, 1, 7) == "Bearer " then
            local payload, err = auth.jwt_verify(string.sub(hdr, 8))
            if payload and not err then
                ctx.user = payload
            end
        end
        return next()
    end
end

return function()
    local app = router.new()
        :use(router.security_headers())
        :use(router.cors({ origin = "*" }))
        :use(router.rate_limit({ max = 200, window = 60 }))
        :use(bearer_auth())

    app:get("/api/health", function(ctx)
        return ctx:json({ ok = true, version = ob.version })
    end)

    app:post("/api/v1/auth/token", function(ctx)
        local body = ctx:json_body() or {}
        local token = auth.jwt_sign({
            sub = body.email or "admin@orbita.dev",
            role = body.role or "admin",
        }, nil, { ttl = 3600 })
        return ctx:json({ token = token, token_type = "Bearer" })
    end)

    register_catalog(app)
    register_orders(app)
    return app
end
```

---

## Step 4: Cached Catalog & Transactional Orders

In `src/apps/orders/routes.tyl`, wrap checkout inside `conn:transaction(...)` so insufficient stock rolls back cleanly and returns `409 Conflict`:

```lua
local db = require("ob:db")
local cache = require("ob:cache")
local Products = require("@catalog/model")
local Orders = require("@orders/model")

return function(app)
    app:post("/api/v1/orders", function(ctx)
        local body = ctx:json_body() or {}
        local data, errs = ctx:validate({
            product_id = "required",
            customer_email = "required|email",
        })
        if errs then
            return ctx:json({ errors = errs }, 422)
        end

        local qty = tonumber(body.qty) or 1
        local ok, result = pcall(function()
            return db.default():transaction(function()
                local prod = Products:find(data.product_id)
                if not prod then error("not_found") end
                if prod.stock < qty then error("insufficient_stock") end
                Products:update(prod.id, { stock = prod.stock - qty })
                return Orders:create({
                    product_id = prod.id,
                    customer_email = data.customer_email,
                    qty = qty,
                    total = prod.price * qty,
                })
            end)
        end)

        if not ok then
            if tostring(result):find("insufficient_stock", 1, true) then
                return ctx:json({ error = "Insufficient stock" }, 409)
            end
            return ctx:json({ error = "Product not found" }, 404)
        end

        cache.delete_prefix("api:products:")
        return ctx:json({ order = result }, 201)
    end)
end
```

---

The tutorial shows the pieces that teach something. `src/apps/orders/model.tyl` is the same shape as
the catalog model (an `orders` table with `product_id`, `customer_email`, `qty` and `total`), and
`@catalog/routes` is an ordinary list and create handler, as in the generated `items` module.

---

## Step 5: Test In-Process & Ship as a Single Binary

```bash
ORBITA_DB=:memory: ob test --allow-env=ORBITA_DB --allow-read=.
ob build src/main.tyl --compile --allow-net --allow-read=. --allow-write=storage --allow-env -o dist/storefront-api
```

**See also:** [Testing Deep Dive](testing-guide.md) · [Deploy with Nginx](../fullstack/deploy-nginx.md)
