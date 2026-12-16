---
name: writing-orbita-db
description: Use when defining models, writing queries, or changing the schema in an Orbita project. Covers SQL (`ob:db` on SQLite, PostgreSQL, MySQL) and documents (`ob:mongo`), plus migrations.
---

# Writing Orbita database code

Reference: `ob docs ob:db`, `ob docs ob:mongo`, `ob search <term>`.
Full guides: https://k-wrk.github.io/Orbita/stdlib/db/ and https://k-wrk.github.io/Orbita/stdlib/mongo/

## Pick the store

- **SQL** (`ob:db`): SQLite, PostgreSQL and MySQL behind one API, chosen by `DATABASE_URL`.
- **Documents** (`ob:mongo`): MongoDB only. It is a separate module on purpose, with no tables,
  joins or `.sql` migrations. `db.connect("mongodb://...")` is rejected; use `ob:mongo`.

## SQL models

Fastest way to start: `ob g model Post title:string:required views:integer`. It writes the model,
a migration for the configured dialect, and a passing test.

```lua
local db = require("ob:db")
local conn = db.default()

local Posts = conn:table("posts", {
    id = db.integer():primary_key():auto_increment(),
    title = db.text():not_null(),
    created_at = db.datetime():default_now(),
})
conn:create_tables(Posts)   -- IF NOT EXISTS: fine for dev, not a migration
return Posts
```

- Always pass values as `?` placeholders; they are rewritten to `$1, $2` on PostgreSQL.
  Never build SQL by concatenating user input.
- Hand-written SQL must run on every dialect you deploy to, or be guarded per dialect.
  SQLite stores booleans as `INTEGER` and datetimes as `TEXT`.

## Migrations

```bash
ob g migration add_slug_to_posts     # migrations/NNN_add_slug_to_posts.sql
ob db migrate | ob db status | ob db rollback --steps 1 | ob db seed
# Scripts and agents have no terminal: add --yes (or set CI). `--dry-run` shows the plan first.
```

Each file has a `-- +migrate Up` and a `-- +migrate Down` section. Write the Down section for
real, and never edit a migration that has already been applied elsewhere; add a new one.
`ob doctor` warns about pending migrations and an unreachable database.

## Habits that protect data

- `ob db migrate`, `rollback`, `seed` and `ob resource apply` show what will change and ask. Without a terminal add
  `--yes` only when the user told you to change that database; never run them on a database you did not create.
- Take a copy with `ob db backup` (SQLite online backup), not `cp`. `--dry-run` shows the plan and writes nothing.
- `ob resource apply` names the migration it writes; do not number migrations by hand.
- Keep one source for default rows: a seed in `seeds/`, not the same rows in a migration and a script.
