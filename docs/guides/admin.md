# Admin UI (experimental spike)

> **Experimental.** `ob:admin` is the 0.9.0 spike for a generated CRUD interface (roadmap DX-14). It
> works and is tested, but it is **not** part of the stable `ob:*` surface and may change or be removed
> before 1.0. This page records what the spike found so the decision can be made on evidence.

`ob:admin` builds list, create, edit and delete pages for your `ob:db` tables **from their schema**,
in the spirit of Django admin. There is nothing to configure per model.

```lua
local router = require("ob:router")
local admin = require("ob:admin")
local Items = require("./apps/items/model")

local app = router.new():use(router.csrf())

admin.mount(app, { Items }, {
    path  = "/admin",                                   -- default
    guard = function(ctx)                               -- required
        return ctx.user ~= nil and ctx.user.role == "admin"
    end,
})
```

| Page | What it does |
| :--- | :--- |
| `GET /admin` | Lists the mounted tables with their row counts. |
| `GET /admin/<table>` | Rows, newest first, 20 per page. |
| `GET /admin/<table>/new`, `POST /admin/<table>` | Create. |
| `GET /admin/<table>/<id>/edit`, `POST /admin/<table>/<id>` | Update. |
| `POST /admin/<table>/<id>/delete` | Delete. |

## Safety

- **`guard` is required.** `mount` refuses to run without one, and every route runs it first; a
  refusal is a 403 [problem document](error-responses.md). An admin without access control is a data
  leak, so there is no default.
- **CSRF.** Forms carry the `_csrf` field, so with `router.csrf()` on, a `POST` without the token is
  rejected (checked against a running server).
- **Escaping.** Every value is HTML-escaped on the way out; a stored `<script>` is shown as text.
- **No mass assignment.** A form writes only the columns it shows. `id`, auto-increment and
  database-filled timestamp columns are not editable, and a posted `id=777` is ignored.

## What the schema gives it

`Table:columns()` (new in 0.9.0, useful on its own) returns each column's `name`, SQL `type`,
`primary_key`, `auto_increment`, `not_null`, `unique`, `default` and `references`. The admin derives
the form from it: `INTEGER` is a number input, `REAL` accepts decimals, a text column named `body`,
`description` or `content` is a textarea, `NOT NULL` without a default is required.

## Findings

What the spike showed, to decide what a real version would cost:

| Finding | Consequence |
| :--- | :--- |
| Column order is **primary key first, then alphabetical**. The DSL takes a Lua table, which keeps no declaration order. | Generated forms are alphabetical. A good admin needs an explicit order, which means a DSL change (an array form), not an admin feature. |
| The schema has types, `NOT NULL`, defaults, `UNIQUE` and `references`, but no labels, no `choices`, no "hidden" or "read only" flag. | Every richer widget (select, date picker, checkbox, password field) needs new column metadata first. |
| `references` is available but the admin does not use it. | Foreign keys show as raw ids. Dropdowns and links need a second query per relation. |
| No search, filter or sort; offset pagination only. | Fine for hundreds of rows, not for large tables. |
| A single integer primary key is assumed. | Composite keys are not supported. |
| Booleans are plain integers in the schema. | No checkbox without a type hint. |
| Tested on SQLite; the code path is dialect-neutral (`select`, `create`, `update`, `destroy`). | PostgreSQL and MySQL should work but are unverified. |
| Authorization is one `guard` for the whole admin. | Per-model and per-action permissions need `ob:auth` policies wired in. |
| The pages are unstyled HTML with a few inline rules. | Theming and layout are open. |

## Recommendation

Ship the spike as **experimental in 0.9.0** (as it is now) and **decide after 1.0**, as the roadmap
already deferred. Reasons:

1. What it does today is useful for internal tools and prototypes, with the safety properties above.
2. Making it good needs schema metadata (ordering, labels, choices, hidden, read-only). Those are
   changes to the frozen `ob:db` surface, so they should be designed once, deliberately, after 1.0.
3. Keeping it out of the stable surface costs nothing: it is one Lua file and one `columns()` method.

If you want it in your project now, use it for internal pages behind a strict `guard`.

## Design for a real version (proposal, not implemented)

The findings above reduce to one missing thing: **column metadata that keeps its order**. The
decision recorded here is the shape of that metadata, so the `ob:db` surface can freeze at 1.0
without closing the door. Nothing below exists yet.

**1. An array form for the column list.** Today a model is `conn:table(name, { col = type, ... })`.
The addition is a second form that takes an array, which keeps declaration order:

```lua
local Posts = conn:table("posts", {
    { "id",    db.integer():primary_key():auto_increment() },
    { "title", db.text():not_null():label("Title") },
    { "state", db.text():choices({ "draft", "published" }):default("draft") },
    { "body",  db.text():label("Text"):widget("textarea") },
    { "token", db.text():hidden() },
    { "created_at", db.datetime():default_now():readonly() },
})
```

The map form keeps working and means "alphabetical, as today". Nothing breaks, so the array form
can arrive in any 1.x release.

**2. Five new column modifiers**, all metadata with no effect on the SQL:

| Modifier | Meaning | Admin behaviour |
| :--- | :--- | :--- |
| `:label("Title")` | Human name | Column header and form label |
| `:choices({ ... })` | Allowed values | A select; also checked by `ctx:validate` as `in:` |
| `:hidden()` | Never shown | Left out of lists and forms (passwords, tokens) |
| `:readonly()` | Shown, not editable | Rendered as text on the edit page |
| `:widget("textarea")` | Input hint | Replaces the guessing by column name |

`Table:columns()` returns them as extra keys (`label`, `choices`, `hidden`, `readonly`, `widget`)
and as a list in declaration order. Adding keys to the returned rows is not a breaking change.

**3. What is deliberately left out of 1.0:** relation dropdowns from `references`, search and
filters, per-model permissions and theming. They need no change to the model DSL, only to
`ob:admin` itself, so they can ship in a minor release.

**Consequence for 1.0.** `ob:db` can freeze as it is: the map form stays valid forever, and the
array form plus the five modifiers are additive. `ob:admin` stays experimental until it uses them.

