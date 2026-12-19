# Resources (`ob g resource`, `ob resource`)

A **resource** is one file, `resources/<name>.toml`, that says what a thing in your app is: its fields,
how they are validated, which endpoints it has and how an admin screen should show it. Orbita turns the
file into a model, CRUD routes, validation, a migration and a test, and keeps them in step when the file
changes.

```bash
ob g resource post title:string:required:unique body:string views:integer
ob resource diff            # what would change, nothing is written
ob resource apply           # write it
```

## Create one

`ob g resource <name> [field:type[:required][:unique][:ref=table][:in=a,b,c][:default=x] ...]` writes `resources/<name>.toml` from the
fields you give and applies it. If the file already exists, give no fields: edit the file, then run
`ob resource apply <name>`.

```bash
ob g resource post title:string:required:unique body:string
ob g resource note title:string:required --store mongo      # ob:mongo instead of ob:db
```

Types are `string`, `integer`, `real`, `boolean` and `datetime`. Besides `required` and `unique`, a
field takes `ref=<table>` (an integer column that points at `<table>(id)`), `in=a,b,c` (the only values
it accepts) and `default=<value>`:

```bash
ob g resource task title:string:required project_id:integer:required:ref=projects \
  status:string:in=todo,doing,done:default=todo
```

It writes:

| File | Whose | Contents |
| :--- | :--- | :--- |
| `src/apps/<name>/model.generated.tyl` | generated | The `ob:db` table (or the `ob:mongo` collection, with a unique index for each `unique` field) |
| `src/apps/<name>/routes.generated.tyl` | generated | The endpoints, with validation and problem-document errors |
| `src/apps/<name>/resource.generated.tyl` | generated | The resource as a Lua table, for tools such as an admin |
| `src/apps/<name>/model.tyl` | **yours** | Starts as `return require("./model.generated")`; add model methods here |
| `src/apps/<name>/routes.tyl` | **yours** | Calls the generated routes; add your own endpoints here |
| `src/apps/<name>/<name>_test.tyl` | **yours** | A test for every action the resource has |
| `migrations/NNN_create_<table>.sql` | yours once written | SQL resources only |

Files named `*.generated.tyl` are rewritten every time you apply. Nothing else is ever overwritten, so
put your code in `model.tyl` and `routes.tyl`. A starter file you delete is written again by the next
`ob resource apply`.

The routes are registered for you where the app is built: the line
`require("./apps/post/routes")(app)` goes in `src/app.tyl` before the `return app` of `create_app` (the
scaffold's layout), or in `src/main.tyl` before `http.serve(` for a project that builds `app` there. When
neither file is shaped like that (no `local app =`, no `return app` or `http.serve(`), the line is printed
instead and you place it.

## The resource file

```toml
store = "sql"                       # "sql" (default) or "mongo"
table = "posts"                     # table or collection; the plural of the name by default
path = "/api/v1/posts"              # URL prefix; /api/v1/<table> by default
actions = ["index", "show", "create", "update", "delete"]
per_page = 20                       # page size of index, at most 200
timestamps = true                   # adds updated_at, refreshed by every update (on for new resources)
scope = "owner_id"                  # integer field that holds ctx.user.id: see "Rows of one user"

[[fields]]
name = "title"
type = "string"
required = true
unique = true
min_length = 2
max_length = 120
label = "Title"

[[fields]]
name = "status"
type = "string"
one_of = ["draft", "live"]
default = "draft"

[[fields]]
name = "author_email"
type = "string"
format = "email"

[[fields]]
name = "password_hash"
type = "string"
hidden = true                       # never returned by the API, never shown by an admin

[admin]
label = "Posts"
list = ["title", "status"]
search = ["title"]
filters = ["status"]
order = "-created_at"
per_page = 50
```

| Field key | Meaning |
| :--- | :--- |
| `name`, `type` | Required. `id`, `_id` and `created_at` are reserved: the model adds them |
| `required` | The create endpoint rejects a body without it (a field with a `default` is not demanded) |
| `unique` | A `UNIQUE` column (SQL) or unique index (Mongo); a duplicate answers `409` |
| `default` | The value when the body has none; must match the type |
| `min_length`, `max_length`, `one_of`, `format`, `pattern` | Validation of string fields; see [Validation options](#validation-options) |
| `min_value`, `max_value` | Lowest and highest value of an `integer` or `real` field |
| `same`, `after`, `required_if` | Rules that look at another field; see [Validation options](#validation-options) |
| `messages`, `example` | Your own text for a failed rule; a passing value for the generated tests |
| `label`, `readonly` | Read by an admin screen |
| `hidden` | Left out of every API response |
| `expires_in = "1h"` | `datetime` field, SQL only, one per resource: when a row is created without a value it is set to now plus this long (`30s`, `15m`, `1h`, `7d`). The model gets `expired()` (a query) and `prune_expired()` (deletes the rows and returns how many) |
| `references = "projects"` | Integer field, SQL only: `REFERENCES projects(id)` plus an index; a missing parent is a `422` (`invalid_reference`) |
| `on_delete = "cascade"` | With `references`: what deleting the parent does to this row. `cascade` removes it, `set_null` clears the column (the field must not be required), `restrict` refuses the delete. Written as `ON DELETE ...` in the migration, so no cleanup code is needed. Shorthand: `ob g resource task project_id:integer:ref=projects:on_delete=cascade` |

The file is checked before anything is written: an unknown key, a reserved or repeated name, a default
of the wrong type, `min_length` above `max_length` or an `[admin]` list naming a missing field is
refused with the reason, and no file is touched.

## Validation options

```toml
[[fields]]
name = "seats"
type = "integer"
required = true
min_value = 1
max_value = 500

[[fields]]
name = "code"
type = "string"
pattern = "[A-Z]{3}-[0-9]+"        # the whole value must match
example = "ABC-1"                  # a value that matches: the generated tests send it
messages = { pattern = "Use the form ABC-123" }

[[fields]]
name = "ends"
type = "string"
format = "date"
after = "starts"                   # later than the field `starts`
```

| Key | Applies to | Rule written into the route |
| :--- | :--- | :--- |
| `format` | string: `email`, `url`, `uuid`, `date`, `datetime`, `slug`, `phone` | the format name |
| `min_value`, `max_value` | integer, real | `min_value:N`, `max_value:N` |
| `pattern` | string | `pattern:<regex>` (`regex` syntax: no lookahead or backreference) |
| `same = "other"` | any field of the same type as `other` | `same:other` |
| `after = "other"` | both fields are `datetime`, or text with `format = "date"` / `"datetime"` | `after:other` |
| `required_if = { field = "other", value = "x" }` | any | `required_if:other,x` on create |
| `messages = { rule = "text" }` | any | the second argument of `ctx:validate` |
| `example` | string | sent by the generated tests; required with `pattern` on a required field |

A boolean field is checked with the `boolean` rule and reaches the model as a boolean. A failure is a `422` problem
document with `errors` (a message per field) and `codes` (the name of the rule that failed, per field). The rules
are listed in the [Validation guide](../guides/validation.md).

## The endpoints

With the defaults, a resource `post` answers:

| Endpoint | Does |
| :--- | :--- |
| `GET /api/v1/posts` | A page: `{ "posts": [...], "page": 1, "per_page": 20, "total": 42 }`; `?page=` and `?per_page=` |
| `GET /api/v1/posts/:id` | `{ "post": {...} }`, or a `404` problem document |
| `POST /api/v1/posts` | Validates, creates, answers `201`; `422` with the errors, `409` on a duplicate |
| `PUT /api/v1/posts/:id` | Updates the fields that are in the body; `404` if it does not exist |
| `DELETE /api/v1/posts/:id` | `{ "deleted": true }` |

Only the actions listed in `actions` exist. `actions = []` makes a resource that is only a model and a
migration: its routes are yours to write (for example when access depends on membership, which
`scope` does not cover).

### Sort, filter and search

`index` reads, besides `page` and `per_page`:

| Query | Does |
| :--- | :--- |
| `sort=-deadline,title` | Sorts by those fields, `-` for descending. Any field that is not hidden, plus `id`, `created_at` and `updated_at`; other names are ignored. Newest first by default |
| `<field>=value` | Equality filter on any field that is not hidden: `?status=done&project_id=3`. `total` counts the filtered rows |
| `q=text` | SQL only: `LIKE %text%` over `admin.search`, or over every string field when there is none |

### Rows of one user

With `scope = "owner_id"` every endpoint answers `401` without `ctx.user`, lists, shows, updates and
deletes only the rows whose `owner_id` is `ctx.user.id` (another user's row is a `404`, so it is not
revealed), and `create` sets `owner_id` from the session; a client cannot send it. Put the middleware
that loads `ctx.user` (see `ob g auth`) before the routes. To share rows with a team, leave `scope`
out and write the check in your own `routes.tyl`.

## Change it: `diff` and `apply`

Edit the file, then look before you write:

```bash
$ ob resource diff post
post:
  + field published (boolean)
  + field sku (string, unique)
  - field views
  migration up: ALTER TABLE posts ADD COLUMN published INTEGER DEFAULT 0;
  note: column posts.sku was not added: it is UNIQUE. Write a migration by hand.
  note: field views was removed: the code stops using it, but the data stays in posts.
```

`ob resource apply` rewrites the generated files and, for a SQL resource, writes the migration for what
is safe on a table that has rows: a new column that is nullable or has a default. It compares the file
with `resources/.applied/<name>.toml`, the copy it keeps of the last apply (commit it). Without a name,
`diff` and `apply` cover every resource.

What it leaves to you, as a `note:`:

- a **new column that is `NOT NULL` without a default, or `UNIQUE`**: existing rows would have no value;
- a **removed field**: the code stops using it, the column stays;
- a **changed type, `required`, `unique` or `default`** of an existing field: the table is not altered.

The generated model already lists the new column, so write the migration before you run the app.
The `store` and the `table` cannot change once applied; `apply` refuses with the reason.

A Mongo resource has no migration: a new field needs nothing, and a `unique` field gets its index when
the model loads.

## Related

- [Project kit & generators](project-kit.md) covers the other `ob g` generators.
- [Database](../stdlib/db.md) and [MongoDB](../stdlib/mongo.md) describe the two stores.

## Rows that expire

A token, an invitation or a reset link stops being valid after a while. Give its `datetime` field `expires_in`
and the model keeps the rest:

```toml
[[fields]]
name = "expires_at"
type = "datetime"
required = true
expires_in = "1h"
```

```lua
local Invite = require("@src/apps/invite/model")
local old = Invite:expired():count()
Invite:prune_expired()
```

`ob db prune` calls `prune_expired()` for every resource that has such a field (`--dry-run` only counts).
Run it on a schedule, for example from a queue job.

## Rows that belong to a team

`scope` gives every row to one user. When a project, a team or an account is shared, name the parent and
the table that says who belongs to it:

```toml
# resources/task.toml
[membership]
parent = "project_id"                    # a required integer field of this resource
table = "project_members"                # columns: project_id, user_id, role
roles = { read = ["viewer", "editor", "owner"], write = ["editor", "owner"], delete = ["owner"] }

[[fields]]
name = "project_id"
type = "integer"
required = true
references = "projects"
```

- The user is `ctx.user.id`; no session is a `401`.
- `index` lists the rows of the parents where the user holds a `read` role.
- A user with no role in the row's parent gets a `404`, never a `403`, so the row's existence is not
  revealed. A user with a role that is not in the list for the action gets a `403` problem document.
- `create` needs a `write` role in the parent named by the body; an update cannot move a row to another parent.
- The join table is a resource you declare yourself (with `project_id`, `user_id` and `role`, and a unique
  pair if you want one row per user and parent). SQL only, and not together with `scope`.
- The generated test covers the non-member `404`, the role that only reads, and the scoped list.

### One level further: a subtask of a task

When the rows belong to a row of another resource (a subtask belongs to a task, and the task to a project), the
roles still live on the project. Say how to get from the intermediate row to it with `[membership.via]`:

```toml
# resources/subtask.toml
[membership]
parent = "task_id"                       # the field of this resource that points at the task
table = "project_members"                # columns: project_id, user_id, role
roles = { read = ["viewer", "editor", "owner"], write = ["editor", "owner"], delete = ["owner"] }

[membership.via]
table = "tasks"                          # the intermediate table
parent = "project_id"                    # its column that points at the project (also a column of the join table)
```

The routes find the task of a subtask, then the user's role in that task's project; everything else works as above
(`404` for someone with no role, `403` for a role that cannot do the action, the list holds only the subtasks of tasks
the user may read). The generated test creates the intermediate row for you.

