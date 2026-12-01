# Recipe: Versioned REST API with Pagination, Filtering & Validation

A complete pattern for building a clean, high-throughput JSON API (`/api/v1`) with cursor pagination, search filtering, strict input validation, and consistent error envelopes.

---

## Complete Example (`src/apps/api_v1/routes.tyl`)

```lua
local db_mod = require("ob:db")
local conn   = db_mod.default()

local Products = conn:table("products", {
    id          = db_mod.integer():primary_key():auto_increment(),
    sku         = db_mod.text():not_null():unique(),
    name        = db_mod.text():not_null(),
    category    = db_mod.text():not_null(),
    price_cents = db_mod.integer():not_null(),
    active      = db_mod.boolean():not_null():default(true),
})

conn:create_tables(Products)

local M = {}

function M.register(app)
    -- GET /api/v1/products?category=books&q=lua&cursor=100&limit=20
    app:get("/api/v1/products", function(ctx)
        local limit = tonumber(ctx.query.limit) or 20
        if limit < 1 then limit = 1 elseif limit > 100 then limit = 100 end

        local cursor = tonumber(ctx.query.cursor)
        local category = ctx.query.category
        local q = ctx.query.q

        local sql = "SELECT id, sku, name, category, price_cents FROM products WHERE active = 1"
        local params = {}

        if category and #category > 0 then
            sql = sql .. " AND category = ?"
            table.insert(params, category)
        end
        if q and #q > 0 then
            sql = sql .. " AND (name LIKE ? OR sku LIKE ?)"
            local pattern = "%" .. q .. "%"
            table.insert(params, pattern)
            table.insert(params, pattern)
        end
        if cursor and cursor > 0 then
            sql = sql .. " AND id < ?"
            table.insert(params, cursor)
        end

        sql = sql .. " ORDER BY id DESC LIMIT ?"
        table.insert(params, limit + 1)

        local rows = conn:query(sql, params)
        local has_more = #rows > limit
        if has_more then
            table.remove(rows)
        end

        local next_cursor = (has_more and #rows > 0) and rows[#rows].id or nil

        return ctx:json({
            data = rows,
            meta = {
                count       = #rows,
                has_more    = has_more,
                next_cursor = next_cursor,
            },
        })
    end)

    -- POST /api/v1/products
    app:post("/api/v1/products", function(ctx)
        local data, errs = ctx:validate({
            sku         = "required|min:3|max:40",
            name        = "required|min:2|max:140",
            category    = "required|in:books,software,hardware",
            price_cents = "required|integer",
        })
        if errs then
            return ctx:json({
                error  = "validation_failed",
                fields = errs,
            }, 422)
        end

        local price = tonumber(data.price_cents)
        if not price or price < 0 then
            return ctx:json({ error = "price_cents must be >= 0" }, 422)
        end

        local ok, created_or_err = pcall(function()
            return Products:create({
                sku         = data.sku,
                name        = data.name,
                category    = data.category,
                price_cents = price,
                active      = 1,
            })
        end)

        if not ok then
            return ctx:json({
                error   = "conflict",
                message = "SKU already exists",
            }, 409)
        end

        return ctx:json({ data = created_or_err }, 201)
    end)
end

return M
```

> [!TIP]
> Cursor pagination (`WHERE id < ? ORDER BY id DESC LIMIT ?`) stays **O(log N)** even on tables with millions of rows, whereas `OFFSET 50000` forces SQLite to scan and discard 50,000 rows on every request.
