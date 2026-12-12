# MongoDB (`ob:mongo`)

## Introduction

MongoDB is a **document store**, not a SQL engine: it has no `CREATE TABLE`, no `JOIN`, and no `.sql` migrations. Forcing it into `ob:db` would mean emulating SQL over BSON and leaving `conn:exec()`, `conn:query()` and the `JOIN` DSL half-broken.

So Orbita ships MongoDB as its own module — **`ob:mongo`** — the same split **Laravel** (`mongodb/laravel-mongodb`), **Django** and **Rails** (`mongoid` vs `ActiveRecord`) make. You keep the familiar ActiveRecord-style ORM, but with a document-shaped API built on real MongoDB semantics.

---

## Configuration & Connecting

Orbita resolves the default connection from `MONGODB_URL` (environment variable) or `[mongo].url` in `config.toml`:

```toml
# config.toml
[mongo]
url = "mongodb://127.0.0.1:27017/orbita"

# Number of driver threads backing the connection pool (default: 4)
pool_size = 4
```

```bash
# .env
MONGODB_URL=mongodb+srv://user:pass@cluster0.example.mongodb.net/orbita
MONGODB_POOL_SIZE=8
```

```lua
local mongo = require("ob:mongo")

-- Uses MONGODB_URL or config.toml [mongo].url
local client = mongo.default()

-- Or connect explicitly
local client = mongo.connect("mongodb://127.0.0.1:27017/orbita")

-- Optional tuning
local client = mongo.connect(uri, { pool_size = 8, timeout_ms = 15000 })

print(mongo.driver()) --> "mongodb"
```

!!! warning "`ob:db` rejects MongoDB URLs"
    `db.connect("mongodb://...")` raises a clear error instead of silently opening a SQLite file. MongoDB is only available through `ob:mongo`.

### Database & Collections

```lua
local db = client:database()          -- database from the URI path
local db = client:database("other")   -- or an explicit database name

local Users = db:collection("users")  -- a collection doubles as the model

print(db:ping())   --> true
print(db:name())   --> "orbita"
```

---

## The Driver Pool

MongoDB operations are network-bound, so Orbita does not talk to the server from your request thread. Each connection owns a **pool of driver threads**, and every driver thread runs its own tokio runtime and MongoDB client.

This design exists because of a hard constraint: the `mongodb` crate's synchronous API is a thin wrapper that calls `.block_on()` on a private runtime, which **panics** when invoked from a thread already inside a runtime — and Orbita's runtime *is* a tokio runtime (the HTTP server runs on hyper). Driver threads sidestep that entirely, and because each one has its own client, requests are genuinely parallel rather than serialized:

| Driver threads | Throughput (local MongoDB) |
| :--- | :--- |
| 1 | ~830 ops/s |
| 4 (default) | ~4900 ops/s |

---

## ActiveRecord-Style ORM

A collection *is* the model. The API mirrors `ob:db`, so the muscle memory transfers:

```lua
local Users = db:collection("users")

-- Create
local ada = Users:create({ name = "Ada", age = 36, active = true })
print(ada._id)   --> "6b1c5e3aec49422f84dc9c4f"

-- Read
local user  = Users:find(ada._id)          -- by _id
local other = Users:find_by({ name = "Ada" }) -- by filter
local rows  = Users:all()

-- Count / existence
Users:count()                    --> 3
Users:count({ active = true })   --> 2
Users:exists({ name = "Ada" })   --> true

-- Update
Users:update(ada._id, { age = 37 })          --> true
Users:update({ age = 40 }):where({ name = "Ada" }):exec()  --> 1 (rows changed)

-- Delete
Users:destroy(ada._id)                       --> true
Users:delete():where({ age = { ["<"] = 18 } }):exec()  --> 0 (rows deleted)
```

!!! tip "`_id` round-trips"
    `create`/`insert` return the generated `ObjectId` as a hex string, and `find(id)`/`destroy(id)`/`update(id, ...)` accept that same string back — Orbita converts it to a real `ObjectId` automatically.

---

## Filtering

`where()` accepts three shapes, all of which translate to BSON filters.

### Equality

```lua
Users:where({ name = "Ada", active = true }):all()
--> { name: "Ada", active: true }
```

### Comparison operators

Use the native BSON spelling or the familiar SQL spelling — both work:

```lua
Users:where({ age = { ["$gte"] = 30 } }):all()   -- native BSON
Users:where({ age = { [">="] = 30 } }):all()     -- SQL-style alias
Users:where("age", ">", 30):all()                -- column / operator / value
```

Supported operators: `=`, `!=` / `<>`, `<`, `<=`, `>`, `>=`, plus the native `$eq`, `$ne`, `$lt`, `$lte`, `$gt`, `$gte`, `$in`, `$nin`, `$exists`, `$regex`, `$not`, `$all`, `$size`, `$elemMatch`, `$type`, `$mod`.

### Logical operators

```lua
Users:where({ ["$or"] = { { name = "Ada" }, { age = 41 } } }):all()
Users:where({ ["$and"] = { { active = true }, { age = { ["$gt"] = 30 } } } }):all()
```

### Null

```lua
Users:where({ deleted_at = nil }):all()   --> { deleted_at: null }
```

---

## Fluent Query Builder

`where()`, `select()`, `where_like()`, `where_regex()` and `where_or_like()` return a **query builder** that chains:

```lua
local recent = Users:where({ active = true })
    :order_by("created_at", "desc")
    :limit(10)
    :offset(20)
    :all()

local first = Users:where({ active = true }):order_by("name"):first()
local total = Users:where({ active = true }):count()
```

| Method | Description |
| :--- | :--- |
| `:where(filters)` | Adds a BSON filter (table, or `column, op, value`). |
| `:where_like(column, pattern)` | SQL `LIKE` semantics: `%` = any run, `_` = one character. |
| `:where_regex(column, pattern, options?)` | Raw MongoDB regular expression (`options` e.g. `"i"`). |
| `:where_or_like({ columns }, pattern)` | Matches the pattern in any of the listed columns. |
| `:order_by(column, "asc" \| "desc")` | Sorts the result. |
| `:select("a", "b")` | Projection — only the listed fields are returned. |
| `:limit(n)` / `:offset(n)` | Paginates the result. |
| `:all()` / `:first()` / `:count()` | Terminates the chain. |

!!! tip "Case sensitivity"
    `where_like` is case-sensitive, matching SQL `LIKE`. Use `where_regex(col, "pattern", "i")` for a case-insensitive match.

---

## Aggregations, Indexes & Raw Operations

```lua
-- Aggregation pipeline
local byCountry = Users:aggregate({
    { ["$group"] = { ["_id"] = "$country", total = { ["$sum"] = 1 } } },
    { ["$sort"] = { total = -1 } },
})

-- Indexes
Users:create_index({ name = 1 })                    -- ascending
Users:create_index({ email = 1 }, { unique = true }) -- unique
local indexes = Users:list_indexes()

-- Distinct values
Users:distinct("country")

-- Raw collection operations
Users:insert_one({ name = "Grace" })
Users:insert_many({ { name = "Alan" }, { name = "Edsger" } })
Users:find({ active = true })
Users:find_one({ name = "Grace" })
Users:update_one({ name = "Grace" }, { ["$set"] = { active = true } })
Users:delete_one({ name = "Grace" })
Users:delete_many({ active = false })
Users:drop()
```

---

## Limits, Operators & Safety

### Server-side JavaScript is blocked by default

MongoDB can run **arbitrary JavaScript inside the database process** through the
`$where` and `$function` operators. If an application builds a filter from user
input, that is remote code execution on the database host.

`ob:mongo` refuses those operators, at any depth:

```lua
Users:find({ ["$where"] = "function(){ return true }" })
--> error: ob:mongo: operator '$where' is not allowed — it executes code on the database server.
```

Only `$and`, `$or`, `$nor`, `$text` and `$comment` are accepted at the top level of
a filter; update documents and aggregation stages have their own allowlists. If you
genuinely need server-side JavaScript, opt in explicitly:

```lua
local client = mongo.connect(uri, { allow_server_side_js = true })
```

### Default result limit

`find_all`, `all`, `where(...):all()` and `aggregate` return **at most 1000
documents** by default, so a large collection cannot exhaust the process memory.
Change it per connection:

```lua
local client = mongo.connect(uri, { default_limit = 5000 })  -- 0 disables the cap
```

### Connection options

```lua
mongo.connect(uri, {
    pool_size = 4,                -- driver threads (1..32)
    timeout_ms = 30000,           -- request timeout
    default_limit = 1000,         -- maximum documents per query (0 = unlimited)
    allow_server_side_js = false, // opt in to $where / $function
})
```

### Type safety of large integers

Luau integers are 32-bit; BSON integers are 64-bit. Values that do not fit are
surfaced **exactly** rather than truncated:

| BSON | Lua |
| :--- | :--- |
| `Int32`, or `Int64` within 32 bits | `number` (integer) |
| `Int64` up to 2⁵³ | `number` (float, exact) |
| `Int64` beyond 2⁵³ | `string` with the exact digits |

---

## BSON ↔ Lua Type Mapping

Lua and BSON do not have identical type systems, so Orbita maps them explicitly:

| BSON | Lua | Notes |
| :--- | :--- | :--- |
| `String` | string | |
| `Int32` / `Int64` | number or string | See [Type safety of large integers](#type-safety-of-large-integers). |
| `Double` | number (float) | |
| `Boolean` | boolean | |
| `Null` | `nil` | |
| `ObjectId` | string | Hex representation, e.g. `"6b1c5e3aec49422f84dc9c4f"`. |
| `DateTime` | string | Readable UTC timestamp. |
| `Document` | table | Nested documents become nested tables. |
| `Array` | table | 1-based, like every other Lua array in Orbita. |

A Lua table becomes a BSON **array** when it has a contiguous `1..n` integer part, and a BSON **document** otherwise.

---

## Permissions

Like every network-touching module, `ob:mongo` is gated by Orbita's permission system:

```bash
ob run src/main.tyl --allow-net
ob run src/main.tyl --allow-net=mongodb://127.0.0.1:27017
```

Or in `ob.toml`:

```toml
[permissions]
net = ["mongodb://127.0.0.1:27017"]
```

---

## Testing

Point the module at a test database and clean up between cases:

```lua
-- tests/users_test.tyl
local mongo = require("ob:mongo")

describe("Users", function()
    it("creates and finds a user", function()
        local client = mongo.connect("mongodb://127.0.0.1:27017/orbita_test")
        local Users = client:database():collection("users")
        Users:delete_many({})

        local created = Users:create({ name = "Ada" })
        assert(Users:find(created._id).name == "Ada")
    end)
end)
```

---

## See Also

- [`ob:db`](db.md) — SQLite, PostgreSQL and MySQL with SQL migrations
- [`ob:config`](config.md) — `config.toml`, profiles and environment variables
- [Testing Guide](../guides/testing-guide.md)
