# `ob:db`, Runtime Config & Migrations

**`ob:db`** combines **Kotlin Exposed**-style declarative table schemas and fluent SQL DSL with **Django / ActiveRecord** single-line CRUD shortcuts — all backed by Orbita's bundled SQLite engine and 100% parameterized against SQL injection.

---

## Runtime Configuration (`config.toml` + `ob:config`)

Separate build config (`ob.toml`) from deploy/runtime config (`config.toml`) so your compiled single-file binary can move between dev, staging, and production without recompiling:

```toml
# config.toml
[server]
host = "127.0.0.1"
port = 3000

[database]
path = "storage/app.db"
```

**12-Factor Precedence:** Environment variables (`HOST`, `PORT`, `ORBITA_DB`) override `config.toml`, which overrides sensible defaults (`127.0.0.1:3000`, `storage/app.db`).

---

## Declarative Models (`ob:db`)

```lua
-- src/apps/tasks/model.tyl
local db_mod = require("ob:db")
local conn = db_mod.default() -- shared singleton from config.toml / $ORBITA_DB

local Tasks = conn:table("tasks", {
    id          = db_mod.integer():primary_key():auto_increment(),
    title       = db_mod.text():not_null(),
    description = db_mod.text():not_null():default(""),
    priority    = db_mod.text():not_null():default("medium"),
    done        = db_mod.boolean():not_null():default(false),
    user_id     = db_mod.integer():references("users", "id"),
    created_at  = db_mod.datetime():not_null():default_now(),
})

conn:create_tables(Tasks)
return Tasks
```

---

## ActiveRecord / Django Shortcuts & Fluent SQL DSL

```lua
-- Direct CRUD shortcuts (no Lua boilerplate needed!)
local created = Tasks:create({ title = "Ship v0.2.0", priority = "high" })
local task    = Tasks:find(created.id)
local exists  = Tasks:exists({ priority = "high" })
local total   = Tasks:count({ done = 0 })

Tasks:update(created.id, { title = "Ship Orbita v0.2.0" })
Tasks:toggle(created.id, "done")
Tasks:destroy(created.id)

-- Fluent SQL DSL with JOINs, LIKE, ordering & pagination
local rows = Tasks:select({ "tasks.id", "tasks.title", "users.name as author" })
    :join("users", "tasks.user_id", "users.id")
    :where({ done = 0 })
    :where_or_like({ "title", "description" }, "%Orbita%")
    :order_by("id", "desc")
    :limit(20)
    :all()

-- Atomic transactions (auto-COMMIT / auto-ROLLBACK on error)
conn:transaction(function()
    Tasks:insert({ title = "Step 1" })
    Tasks:insert({ title = "Step 2" })
end)
```

---

## SQL Migrations (`ob db migrate`)

Track schema evolution cleanly with sequential SQL files in `migrations/`:

```bash
# 1. Generate a new migration
ob g migration add_due_date_to_tasks
# -> migrations/001_add_due_date_to_tasks.sql

# 2. Check status
ob db status
#   [pending] 001_add_due_date_to_tasks.sql

# 3. Apply pending migrations transactionally
ob db migrate
#   [OK] 001_add_due_date_to_tasks.sql
```

Applied migrations are recorded in `_orbita_migrations` inside your configured database.
