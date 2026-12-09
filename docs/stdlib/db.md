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

---

## PostgreSQL & MySQL Drivers

`ob:db` supports **SQLite**, **PostgreSQL**, and **MySQL** through the exact same API (`db.default()`, `db.connect(url)`, `conn:table(...)`, `:join`, `:transaction`). Switch drivers simply by changing `[database].path` (or `ORBITA_DB` / `DATABASE_URL`):

```toml
# config.toml
[database]
url = "postgres://user:pass@127.0.0.1:5432/orbita"
# or: url = "mysql://user:pass@127.0.0.1:3306/orbita"
# or: path = "storage/app.db"
```

- Placeholders (`?`) are automatically rewritten to `$1, $2, ...` for PostgreSQL.
- `conn:driver()` returns `"sqlite"`, `"postgres"`, or `"mysql"`.
- DDL (`create_tables`) adapts automatically (`BIGSERIAL` on Postgres, `BIGINT AUTO_INCREMENT` on MySQL, `INTEGER PRIMARY KEY AUTOINCREMENT` on SQLite).

## Rollback & Seeders (`ob db rollback`, `ob db seed`)

Include `-- +migrate Up` and `-- +migrate Down` sections in your `.sql` migrations to support rollbacks across SQLite, PostgreSQL, and MySQL:

```bash
ob db migrate              # Apply pending migrations
ob db rollback             # Roll back the last migration (--steps N for multiple)
ob db seed                 # Run seeds/seed.tyl (or pass a custom path)
ob db status               # Inspect applied vs pending migrations
```

---

## Connection Pooling & Concurrency

Orbita optimizes database concurrency automatically per driver so you rarely need manual pool tuning:

- **SQLite (WAL Reader Pool)**: Disk-backed SQLite databases automatically enable `PRAGMA journal_mode = WAL`, `synchronous = NORMAL`, `busy_timeout = 5000`, and open a **4-connection read-only pool** alongside the primary writer connection. Read queries (`SELECT`) are distributed round-robin across readers while writes and transactions serialize cleanly on the writer.
- **PostgreSQL**: `db.connect("postgres://...")` opens a **4-connection round-robin pool** automatically, pinning slot 0 for the duration of any `conn:transaction(...)`.
- **MySQL**: Backed by `mysql::Pool` with dedicated transaction connections when inside `conn:transaction(...)`.

## Best Practices & Gotchas

- **Use `conn:transaction(fn)` for multi-step writes**: Any `error(...)` thrown inside `fn` automatically executes `ROLLBACK` across SQLite, PostgreSQL, and MySQL.
- **Isolated tests with `:memory:`**: Pass `ORBITA_DB=:memory:` when running `ob test` so every test suite executes in milliseconds against a clean in-memory database without touching `storage/app.db`.
- **Query builder syntax**: Pass column lists as a table (`Posts:select({ "posts.*", "users.name as author" })`), join with 3 arguments (`:join("users", "users.id", "posts.author_id")`), and sort with 2 arguments (`:order_by("id", "DESC")`).

**See also:** [Validation & Forms](../fullstack/validation.md) · [Three-Layer Caching](cache.md)
