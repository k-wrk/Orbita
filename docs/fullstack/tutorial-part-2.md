# Tutorial — Part 2: Database, Migrations & Models

In **Part 2**, we will create the SQLite schema using transactional SQL migrations (`ob db migrate`) and build clean Django/Exposed-style models using `ob:db`.

---

## 1. Generate & Run a SQL Migration

Create a new numbered migration file:

```bash
ob g migration create_blog_tables
```

Edit `migrations/001_create_blog_tables.sql`. Keep the `-- +migrate Up` and `-- +migrate Down` markers the
generator wrote: the SQL under `Up` is applied, and the SQL under `Down` is what `ob db rollback` runs.

```sql
-- +migrate Up
CREATE TABLE IF NOT EXISTS users (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    email TEXT NOT NULL UNIQUE,
    password_hash TEXT NOT NULL,
    created_at TEXT DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE IF NOT EXISTS posts (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    author_id INTEGER NOT NULL REFERENCES users(id),
    title TEXT NOT NULL,
    slug TEXT NOT NULL UNIQUE,
    body TEXT NOT NULL,
    published INTEGER NOT NULL DEFAULT 1,
    created_at TEXT DEFAULT CURRENT_TIMESTAMP
);

-- +migrate Down
DROP TABLE IF EXISTS posts;
DROP TABLE IF EXISTS users;
```

!!! note "This SQL is for SQLite"
    `AUTOINCREMENT` is SQLite's. On PostgreSQL write `id BIGSERIAL PRIMARY KEY` (and `BIGINT` for
    `author_id`); on MySQL `id BIGINT PRIMARY KEY AUTO_INCREMENT`. Everything after this step is the
    same on all three.

Apply pending migrations and verify status:

```bash
ob db migrate
ob db status
```

Orbita executes each migration inside a transaction and records it in `_orbita_migrations`.

---

## 2. Define Models (`ob:db`)

`db.default()` opens the shared SQLite connection configured in `config.toml` (or `ORBITA_DB`). Each app defines its own `model.tyl` and returns the table object directly.

**`src/apps/auth/model.tyl`**

```lua
local db = require("ob:db")
local conn = db.default()

local Users = conn:table("users", {
    id = db.integer():primary_key():auto_increment(),
    name = db.text():not_null(),
    email = db.text():not_null():unique(),
    password_hash = db.text():not_null(),
    created_at = db.text():default("CURRENT_TIMESTAMP"),
})

return Users
```

**`src/apps/posts/model.tyl`**

```lua
local db = require("ob:db")
local conn = db.default()

local Posts = conn:table("posts", {
    id = db.integer():primary_key():auto_increment(),
    author_id = db.integer():not_null(),
    title = db.text():not_null(),
    slug = db.text():not_null():unique(),
    body = db.text():not_null(),
    published = db.integer():default(1),
    created_at = db.text():default("CURRENT_TIMESTAMP"),
})

return Posts
```

!!! note "Replace the generated placeholders"
    `ob g app` also wrote a sample page, `src/apps/<name>/routes/index.tyl`, that calls `model.items()`.
    Your new models do not have that function, so a page that still uses it answers 500. Part 3 rewrites
    the `posts` page; delete `src/apps/auth/routes/index.tyl` and `index.html`, since the auth app only
    needs the routes you add in Part 4.

---

## 3. ActiveRecord Shortcuts & `JOIN` Queries

With `Posts` and `Users`, you get both zero-boilerplate CRUD shortcuts and a fluent SQL query builder:

```lua
-- ActiveRecord-style shortcuts
local created = Posts:create({        -- returns the new record, with its generated id
    author_id = 1,
    title = "Hello Orbita",
    slug = "hello-orbita",
    body = "First post powered by Luau + Rust!",
})
local post = Posts:find(created.id)
Posts:update(created.id, { title = "Hello Orbita v0.2" })
Posts:destroy(created.id)

-- Fluent SQL DSL with JOIN
local published_posts = Posts
    :select({ "posts.id", "posts.title", "posts.body", "posts.created_at", "users.name AS author_name" })
    :join("users", "users.id", "posts.author_id")
    :where("posts.published", "=", 1)
    :order_by("posts.id", "desc")
    :limit(20)
    :all()
```

---

**Previous:** [← Part 1: Project & Routing](tutorial-part-1.md) · **Next:** [Part 3: Views, Templates & Components →](tutorial-part-3.md)
