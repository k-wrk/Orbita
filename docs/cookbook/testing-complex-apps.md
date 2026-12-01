# Recipe: Fast Integration Testing for Complex Apps (`ob test`)

Because `ob:router` exposes `app:handle(req)` directly and both `ob:db` and `ob:queue` support `":memory:"` SQLite databases, you can write **full end-to-end integration tests** (middlewares, auth, validation, DB queries, SSR HTML, and background jobs) that execute in **milliseconds** without binding a TCP port.

---

## Example: Testing an App Factory (`tests/orders_test.tyl`)

Structure your app so `create_app(db_path)` returns the configured router (making it trivially testable with `":memory:"`):

```lua
-- tests/orders_test.tyl
local router = require("ob:router")
local db_mod = require("ob:db")
local queue  = require("ob:queue")
local json   = require("ob:json")

local function create_test_app()
    local conn = db_mod.connect(":memory:")
    local q = queue.open(":memory:")

    local Orders = conn:table("orders", {
        id    = db_mod.integer():primary_key():auto_increment(),
        item  = db_mod.text():not_null(),
        total = db_mod.real():not_null(),
    })
    conn:create_tables(Orders)

    local app = router.new()
        :use(router.metrics())
        :post("/api/orders", function(ctx)
            local data, errs = ctx:validate({
                item  = "required|min:2",
                total = "required",
            })
            if errs then
                return ctx:json({ errors = errs }, 422)
            end
            local created = Orders:create({
                item  = data.item,
                total = tonumber(data.total),
            })
            q:push("order_created", { order_id = created.id })
            return ctx:json(created, 201)
        end)

    return app, q
end

-- 1. Reject invalid payloads with 422
local app, q = create_test_app()
local bad = app:handle({
    method  = "POST",
    path    = "/api/orders",
    headers = { ["content-type"] = "application/json" },
    body    = json.encode({ item = "A" }),
})
assert(bad.status == 422, "expected 422, got " .. tostring(bad.status))

-- 2. Create order and verify background job was queued
local good = app:handle({
    method  = "POST",
    path    = "/api/orders",
    headers = { ["content-type"] = "application/json" },
    body    = json.encode({ item = "Mechanical Keyboard", total = 149.90 }),
})
assert(good.status == 201)
local created = json.decode(good.body)
assert(created.id == 1)

-- 3. Process queued job synchronously inside the test
local handled_id = nil
local count = q:process_once({
    order_created = function(p) handled_id = p.order_id end,
})
assert(count == 1 and handled_id == 1)

-- 4. Verify Prometheus /metrics endpoint responds 200
local metrics_res = app:handle({ method = "GET", path = "/metrics", headers = {} })
assert(metrics_res.status == 200)
assert(metrics_res.body:find("orbita_http_requests_total", 1, true) ~= nil)

print("All integration assertions passed!")
```

Run the entire suite with:

```bash
ob test
```
