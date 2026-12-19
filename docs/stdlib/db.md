# Database & Query Builder (`ob:db`)

## Introduction

Working with databases shouldn't force you to choose between verbose boilerplate ORMs and fragile hand-concatenated SQL strings. **Orbita's `ob:db` module** combines the best of **Kotlin Exposed**, **Laravel Eloquent**, and **Rails ActiveRecord** inside a native Rust database engine that speaks **SQLite**, **PostgreSQL**, and **MySQL / MariaDB** out of the box — with zero external C libraries or drivers to install.

Whether you are prototyping locally with an embedded SQLite WAL database or deploying to a managed PostgreSQL or MySQL cluster in production, your TypeLua schema definitions, fluent queries, joins, and transactions remain **100% identical**.

---

## Configuration & Multi-Driver Connections

Orbita resolves your default database connection from `DATABASE_URL` (environment variable) or `[database].url` in `config.toml`, falling back to `storage/app.db` (SQLite) if neither is set.

```toml
# config.toml
[database]
# Local SQLite (default — zero setup)
url = "storage/app.db"

# Or switch to PostgreSQL in production:
# url = "postgres://orbita:secret@db.internal:5432/orbita_prod"

# Or MySQL / MariaDB:
# url = "mysql://orbita:secret@db.internal:3306/orbita_prod"
```

### Opening a Connection
Inside your models or services, call `db.default()` to connect to your configured database, or `db.connect(target)` to open a specific database (such as `:memory:` in unit tests):

```lua
local db = require("ob:db")

-- Uses DATABASE_URL or config.toml [database].url
local conn = db.default()

-- Inspect the active SQL dialect at runtime ("sqlite" | "postgres" | "mysql")
print("Connected driver:", conn:driver())
```

### Automatic Connection Pooling & Tuning
Under the hood, Orbita automatically configures each driver for production throughput:

| Driver | Connection URL | Built-in Engine Optimizations |
| :--- | :--- | :--- |
| **SQLite** | `storage/app.db` or `:memory:` | Enables **WAL mode**, `foreign_keys = ON`, `synchronous = NORMAL`, `busy_timeout = 5000`, `16 MiB` page cache, `prepare_cached`, plus a **4-reader pool + 1 writer** so concurrent `SELECT`s never block writes. |
| **PostgreSQL** | `postgres://...` or `postgresql://...` | Opens a **4-connection round-robin pool**, automatically rewrites `?` placeholders to `$1, $2, ...`, and maps `auto_increment()` primary keys to `BIGSERIAL PRIMARY KEY`. |
| **MySQL / MariaDB** | `mysql://...` | Uses a native **pooled `mysql::Pool`**, maps `auto_increment()` to `BIGINT PRIMARY KEY AUTO_INCREMENT`, and maps unique/PK text columns to `VARCHAR(255)`. |

!!! tip "Write Portable SQL Once"
    Because Orbita's PostgreSQL backend automatically rewrites `?` placeholders into `$1, $2, ...` (while ignoring `?` inside quoted string literals), even your raw SQL queries (`conn:query("SELECT * FROM users WHERE email = ?", { email })`) work unchanged across SQLite, PostgreSQL, and MySQL.

---

## Defining Tables & Schemas (Exposed-Style DSL)

Rather than scattering column names across dozens of files, Orbita encourages defining each table once in your feature's `model.tyl` using `conn:table(name, columns)`:

```lua
-- src/apps/issues/model.tyl
local db = require("ob:db")
local conn = db.default()

local Issues = conn:table("issues", {
    id          = db.integer():primary_key():auto_increment(),
    title       = db.text():not_null(),
    description = db.text():not_null(),
    status      = db.text():not_null():default("open"),
    priority    = db.text():not_null():default("medium"),
    author_id   = db.integer():not_null():references("users", "id"),
    created_at  = db.datetime():default_now(),
})

return Issues
```

### Available Column Builders & Modifiers

| Column Type | Modifier Chain | Dialect DDL (SQLite / Postgres / MySQL) |
| :--- | :--- | :--- |
| `db.integer()` | `:primary_key():auto_increment()` | `INTEGER PRIMARY KEY AUTOINCREMENT` / `BIGSERIAL PRIMARY KEY` / `BIGINT PRIMARY KEY AUTO_INCREMENT` |
| `db.text()` | `:not_null()`, `:unique()`, `:default("val")` | `TEXT` (`VARCHAR(255)` for `unique`/`PK` on MySQL) |
| `db.real()` | `:not_null()`, `:default(0.0)` | `REAL` / `DOUBLE PRECISION` / `DOUBLE` |
| `db.boolean()` | `:default(false)` | `INTEGER` (`0`/`1`) |
| `db.datetime()` | `:default_now()` | `TEXT DEFAULT (datetime('now'))` / `TEXT DEFAULT CURRENT_TIMESTAMP` / `TEXT DEFAULT (UTC_TIMESTAMP())` |
| `db.blob()` | `:not_null()` | `BLOB` / `BYTEA` / `BLOB` |
| Any column | `:references("users", "id")` | `REFERENCES users(id)` foreign key constraint |

### Column types and what Lua sees

The column builders create the same *portable* columns everywhere: booleans are `INTEGER` and dates
are `TEXT`, so a row reads the same on SQLite, PostgreSQL and MySQL. That is a decision, not a gap:
`BOOLEAN` and `TIMESTAMPTZ` would make `row.published` a boolean on one database and `1` on another.

Tables you create yourself in a migration can use any type of the database. Values cross the border
like this:

| Database type | In a row (Lua) | When you write |
| :--- | :--- | :--- |
| integers, `FLOAT`/`DOUBLE` | number | numbers, or text such as `"19.9"` (converted) |
| PostgreSQL `BOOLEAN` | `true` / `false` | `true`, `false`, `0`, `1`, `"yes"`, `"off"`, ... |
| MySQL `BOOLEAN` (`TINYINT(1)`), SQLite | `1` / `0` | the same |
| `DATE` | `"2026-12-12"` | the same text |
| `DATETIME`, `TIMESTAMP`, `TIMESTAMPTZ` | `"2026-12-12 15:16:27"`, with `.ffffff` when it has fractions; PostgreSQL `TIMESTAMPTZ` is returned in UTC | text the database accepts (`"2026-12-12T15:16:27+02:00"`) |
| `TIME` | `"08:30:00"` | the same |
| `NUMERIC`, `DECIMAL` | text with its scale, `"19.90"` (a number would lose digits) | text or number |
| `JSON`, `JSONB` | the JSON text (decode with `ob:json`) | JSON text |
| PostgreSQL `UUID` | `"123e4567-..."` | the same |
| `BYTEA`, `BLOB` | binary string | binary string |

A value the column cannot take is an error that names the parameter or quotes the server's message
(`invalid input syntax for type date`), never a silent `nil`.

For tests or quick scripts, you can create tables directly from your model definitions with `conn:create_tables(Users, Issues)`. For production applications, prefer versioned SQL migrations (`ob db migrate`).

---

## ActiveRecord / DAO Shortcuts

Every table object returned by `conn:table(...)` comes with ergonomic ActiveRecord-style methods for common single-record operations — keeping your services concise and readable:

```lua
-- Insert a row and immediately return the newly created record (with its generated `id`)
local issue = Issues:create({
    title       = "Fix login redirect",
    description = "After login, redirect back to the original URL.",
    priority    = "high",
    author_id   = 1,
})
print(issue.id, issue.status) --> 1, "open"

-- Fetch a single record by primary key (returns nil if not found)
local found = Issues:find(1)

-- Fetch the first row matching a table of exact matches (nil if none)
local urgent = Issues:find_by({ priority = "high", status = "open" })

-- Fetch all rows in the table
local all_issues = Issues:all()

-- Count rows (optionally filtered by a table of exact matches)
local total = Issues:count()
local open_count = Issues:count({ status = "open" })

-- Check if at least one matching row exists
if Issues:exists({ title = "Fix login redirect" }) then
    print("Duplicate title!")
end

-- Update specific fields by ID (returns true if a row was updated)
Issues:update(issue.id, { status = "closed", priority = "low" })

-- Toggle a boolean/0-1 column by ID in one atomic query
Issues:toggle(issue.id, "pinned")

-- Delete a record by ID (returns true if deleted)
Issues:destroy(issue.id)
```

---

### Reading the Schema (`Table:columns()`)

A table knows its own schema, so tools can work from it instead of repeating it:

```lua
for _, col in ipairs(Items:columns()) do
    print(col.name, col.type, col.not_null)
end
-- id          INTEGER  false   (primary_key, auto_increment)
-- created_at  DATETIME false
-- name        TEXT     true
-- price       REAL     false   (default "0")

Items:table_name()   -- "items"
Items:primary_key()  -- "id"
```

Each column has `name`, `type`, `primary_key`, `auto_increment`, `not_null`, `unique`, and, when
set, `default` and `references` (`"table.column"`). The order is **primary key first, then
alphabetical**: the schema is a Lua table, which keeps no declaration order. The built-in
[Admin UI](../guides/admin.md) is built on this.

## Fluent Query Builder

When you need filtering, searching, sorting, pagination, or `JOIN`s, call `:select(...)` or `:where(...)` on a table to enter the **Fluent Query Builder**. Every builder method returns the builder itself so you can chain clauses cleanly, and executes only when you call a terminal method (`:all()`, `:first()`, `:count()`, or `:exec()`).

### Filtering with `:where()`, `:where_in()`, `:where_like()`, and `:where_or_like()`

```lua
-- Exact match via table
local urgent = Issues:select()
    :where({ status = "open", priority = "urgent" })
    :order_by("created_at", "desc")
    :limit(20)
    :all()

-- Comparison operators: =, !=, <>, <, <=, >, >=, LIKE
local recent = Issues:select()
    :where("id", ">", 100)
    :where("status", "!=", "archived")
    :order_by("id", "desc")
    :limit(10)
    :offset(20)
    :all()

-- Search across a single column or multiple columns (OR LIKE)
local matches = Issues:select()
    :where_or_like({ "title", "description" }, "%timeout%")
    :all()
```

### Joining Tables (`:join()` & `:left_join()`)
When querying across related tables, use `:join` (INNER JOIN) or `:left_join` (LEFT JOIN) along with qualified column names (`table.column`) and aliases (`table.column as alias`):

```lua
local rows = Issues:select({
        "issues.*",
        "users.name as author_name",
        "users.email as author_email",
    })
    :left_join("users", "issues.author_id", "users.id")
    :where("issues.id", "=", issue_id)
    :order_by("issues.created_at", "desc")
    :first()
```

!!! note "Qualified Column Validation"
    `ob:db` validates every identifier in `:select()`, `:join()`, `:left_join()`, `:where()`, `:where_in()`, `:where_like()`, `:where_or_like()`, and `:order_by()`. Both plain column names (`status`) and table-qualified names (`issues.status`) are accepted, while arbitrary SQL fragments are rejected immediately to prevent SQL injection.

### Bulk Updates & Deletes
You can also build filtered `UPDATE` and `DELETE` queries without loading rows into memory first:

```lua
-- Close all stale draft issues in a single query
local affected = Issues:update({ status = "closed" })
    :where({ status = "draft" })
    :exec()

-- Delete old audit logs
Issues:delete()
    :where("id", "<", 500)
    :exec()
```

---

## Transactions & Atomic Rollbacks

Whenever an operation must modify multiple tables atomically — such as creating an order and decrementing product stock, or transferring funds between accounts — wrap it in `conn:transaction(fn)`.

- If `fn()` returns normally, Orbita **commits** the transaction automatically.
- If `fn()` throws an error (via `error(...)` or a failed constraint), Orbita **rolls back** every statement inside the block and re-raises the error.

```lua
local order = conn:transaction(function()
    local product = Products:find(product_id)
    if not product or product.stock < qty then
        error("Insufficient stock")
    end

    Products:update(product.id, { stock = product.stock - qty })

    return Orders:create({
        product_id  = product.id,
        quantity    = qty,
        total_cents = product.price_cents * qty,
    })
end)
```

!!! warning "Keep Transactions Short"
    Never make external HTTP calls (`http.fetch`), send emails, or sleep inside `conn:transaction(...)`. On SQLite, an open write transaction holds the single writer lock; keep transactions strictly to fast database operations and enqueue side effects with `ob:queue` afterwards.

---

## Raw SQL Escape Hatch

For advanced queries such as `GROUP BY`, window functions, CTEs (`WITH ...`), or database-specific features, use `conn:query(sql, params)` for reads and `conn:exec(sql, params)` for writes:

```lua
local summary = conn:query([[
    SELECT status, COUNT(*) AS total
    FROM issues
    WHERE author_id = ?
    GROUP BY status
    ORDER BY total DESC
]], { user_id })

for _, row in ipairs(summary) do
    print(row.status, row.total)
end
```

---

## Generating a Model (`ob g model`)

One command writes the model, its migration and a passing test:

```bash
ob g model Post title:string:required body:string views:integer published:boolean
```

```text
  + src/models/post.tyl
  + src/models/post_test.tyl
  + migrations/001_create_posts.sql
```

Fields are `name:type` with optional `:required` and `:unique` modifiers. Types are `string`
(or `text`), `integer`, `real`, `boolean`, `datetime` and `blob`. `id` and `created_at` are added
for you. The model name may be `Post`, `BlogPost` or `blog_post`; the table is the plural in
snake case (`blog_posts`, `categories`).

The migration is written for the dialect configured in `[database]` (SQLite, PostgreSQL or MySQL),
using the same DDL that `conn:create_tables()` emits, so the two never disagree. Apply it with
`ob db migrate`; the generated test creates, reads and deletes one record. The command refuses to
overwrite an existing model or test, and a rejected field list writes nothing.

---

## Migrations & Seeding (`ob db`)

Orbita ships with a built-in SQL migration runner that works across SQLite, PostgreSQL, and MySQL. Each migration file lives in `migrations/` and contains both `Up` and `Down` sections:

```bash
# Create an empty, numbered migration file (migrations/NNN_create_issues.sql)
ob g migration create_issues

# Apply all pending migrations
ob db migrate

# Or: write a migration from your models (see "Schema-derived migrations" below)
ob db migrate --generate

# Inspect which migrations have been applied
ob db status

# Roll back the last migration (or --steps 3)
ob db rollback --steps 1

# Run the seeds that have not run yet (seeds/*.tyl, in name order)
ob db seed

# Get a database ready in one command (see below)
ob db prepare
```

```sql
-- migrations/20260401120000_create_issues.sql
-- +migrate Up
CREATE TABLE IF NOT EXISTS issues (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    title TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'open',
    created_at TEXT DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_issues_status ON issues (status);

-- +migrate Down
DROP TABLE IF EXISTS issues;
```


### Asking first, dry runs and backups

`ob db migrate`, `rollback`, `prepare` and `seed` (and `ob resource apply`) print the target (`SQLite file
storage/app.db`, or the driver, host and database name of a server; never the password) and what will change:

```bash
ob db migrate --dry-run        # print the plan and change nothing; a missing SQLite file is not created
ob db migrate                  # on a terminal: print the plan and ask; in a script: needs --yes (or CI set)
ob db migrate --yes
ob db migrate --no-backup      # skip the SQLite backup below
ob db backup                   # copy the SQLite database to storage/backups/ now
```

- **No terminal, `CI` unset:** the command refuses unless `--yes` is given. With `CI` set (most pipelines) it runs.
  A command with nothing to change does not ask.
- **Backups.** Before `migrate`, `rollback` or `prepare` changes a SQLite file, it is copied to
  `storage/backups/<name>-<YYYYMMDD-HHMMSS>.db` with SQLite's online backup API. A plain `cp` of a live database
  loses the rows that are still in the `-wal` file; the online backup does not. PostgreSQL and MySQL are not
  copied: `ob db backup` says so and points to `pg_dump` and `mysqldump`.

### One command to get ready (`ob db prepare`)

```bash
ob db prepare            # open the database, apply pending migrations, seed it the first time
ob db prepare --no-seed  # same, without seeding
```

It opens the configured database (a SQLite file and its directory are created if missing;
PostgreSQL and MySQL must already exist and be reachable), applies pending migrations, and runs
the seeds (see below) **only when this run initialised the database**, meaning no
migration had been applied before. Running it again, or after adding a migration, never reseeds, so it
is safe in a deploy script or a container entrypoint.

### Seeds (`ob db seed`)

Every file of `seeds/*.tyl` is a seed, run in name order (`01_users.tyl`, `02_demo.tyl`). Each seed that runs is
recorded in the `_orbita_seeds` table with a checksum of its file, so:

```bash
ob db seed                          # runs the seeds that have not run; the others are skipped
ob db seed --only 02_demo --force   # runs one again
ob db seed seeds/extra.tyl          # runs this script once, records nothing
ob db status                        # lists migrations, then seeds: applied, pending or changed
```

- A seed **edited after it ran** is shown as `changed` by `ob db seed`, `ob db status` and `ob doctor`. It is never
  run again silently; `--force` runs it.
- A project with only `seeds/seed.tyl` (or `database/seed.tyl`) has one seed, named `seed`, and works as before. When both files exist, `seeds/seed.tyl` wins and `database/seed.tyl` is ignored.
  A project that seeded before 0.9.18 has nothing recorded, so its first `ob db seed` after the upgrade runs the
  seed once more and records it; `ob db prepare` still never reseeds an existing database.
- The migration lock guards seeds too: two instances never seed at the same time.
- Write seeds so that running them again with `--force` is harmless (look a row up before you insert it).

### Schema-derived migrations (`ob db migrate --generate`)

Instead of writing SQL by hand, let Orbita compare your models with the database:

```bash
ob db migrate            # first, bring the database up to date
# ...edit a model: add `stock = db.integer():default(0)` to `Items`...
ob db migrate --generate --name add_item_stock
```

```text
Wrote migrations/002_add_item_stock.sql (1 statement(s)).
Review it, then apply it with `ob db migrate`.
```

The command loads `src/main.tyl` (with `http.serve` disabled), `src/models/*.tyl` and
`src/apps/*/model.tyl`, and records every `conn:table(name, columns)`. While it does, `create_tables`
and `create_table` do nothing, so nothing is created in the database. It then reads the live
schema (SQLite, PostgreSQL or MySQL) and writes **only the changes that are safe for existing rows**:

| Difference | Result |
| :--- | :--- |
| A model whose table does not exist | `CREATE TABLE IF NOT EXISTS`, rollback drops it |
| A column the table lacks | `ALTER TABLE ... ADD COLUMN`, rollback drops the column |
| A column that cannot be added in place (`PRIMARY KEY`, `UNIQUE`, `NOT NULL` without a default, or on SQLite a non-constant default such as `default_now()`) | A **note**; write that migration by hand |
| A table or column that only the database has | A **note**; it is left alone |
| A changed column type or constraint | Not detected |

It never applies anything and it never drops or alters existing data. It refuses to run while
migrations are pending, so the diff is taken against an up-to-date database. Always read the
generated file before `ob db migrate`.

!!! note "Top-level code runs"
    Like `ob routes`, the command executes your entry point's top-level code (minus the HTTP
    server). Keep side effects such as seeding out of module scope.

---

## Avoiding the N+1 Query Problem

A common performance trap is fetching a list of parent records and then running a query inside a `for` loop for each item:

```lua
-- ❌ BAD (N+1 queries: 1 query for issues + N queries for authors)
local issues = Issues:all()
for _, issue in ipairs(issues) do
    issue.author = Users:find(issue.author_id)
end

-- ✅ GOOD (1 single JOIN query)
local issues = Issues:select({ "issues.*", "users.name as author_name" })
    :left_join("users", "issues.author_id", "users.id")
    :order_by("issues.id", "desc")
    :all()
```

---

## Testing with In-Memory SQLite

In `ob test`, you can point `DATABASE_URL=":memory:"` or call `db.connect(":memory:")` to run your entire repository layer at full speed with zero disk I/O and complete test isolation between test cases.
