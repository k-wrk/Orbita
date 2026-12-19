# Code Generators (`ob g`)

## Introduction

`ob g` (short for `ob generate`) scaffolds consistent feature modules, routes, components, models,
resources, authentication, migrations, message catalogues, and custom CLI commands. Every generator
follows Orbita's project layout and never overwrites existing hand-written files without telling you.

Reach for a generator before you create a file by hand, whether you or an agent is writing the code: run it, run `ob test`, then edit only what is specific to the project. Do not rewrite a generated file from scratch; if the shape changes, generate again and merge. When no generator covers the case, write it by hand.

| Subcommand | What it creates |
| :--- | :--- |
| `ob g app <name>` | Modular feature app under `src/apps/<name>/` (`model.tyl`, `service.tyl`, `routes/`) |
| `ob g route <app>/<path>` | Paired `.tyl` controller + `.html` template in `src/apps/<app>/routes/<path>` |
| `ob g component <app>/<name>` | Separated component (`<name>.tyl`, `<name>.html`, `<name>.css`) |
| `ob g model <Name> [fields...]` | `ob:db` model, SQL migration, and unit test |
| `ob g resource <name> [fields...]` | Declarative `resources/<name>.toml` + model, CRUD routes, validation, migration, and test |
| `ob g auth` | Complete Argon2id authentication module (login, register, logout, signed session middleware) |
| `ob g migration <name>` | Sequential `migrations/NNN_<name>.sql` with `-- +migrate Up` and `-- +migrate Down` |
| `ob g icon <name>` | One [Heroicons](https://heroicons.com) icon in `public/icons/` and its CSS class |
| `ob g locale <lang>` | Message catalogue in `locales/<lang>.toml` for `ob:i18n` |
| `ob g command <name>` | Custom Artisan-style CLI command in `src/commands/<name>.tyl` (`ob cmd <name>`) |

---

## Modular App (`ob g app`)

Creates a self-contained feature slice under `src/apps/<name>/`:

```bash
ob g app billing
```

Generated layout:

```text
src/apps/billing/
  model.tyl
  service.tyl
  routes/
    index.tyl
    index.html
```

Mount the generated routes in `src/app.tyl` (or `src/main.tyl`):

```lua
app:mount_dir("/billing", "src/apps/billing/routes")
```

---

## Paired Route (`ob g route`)

Creates a `.tyl` controller and matching `.html` view inside an existing app using the `<app>/<path>` format:

```bash
ob g route billing/invoices
ob g route billing/invoices/[id]
```

Dynamic segments (`[id]`, `[slug]`) are automatically mapped to `ctx.params.id` / `ctx.params.slug`.
Page handlers (`load`, `action`, `GET`, `POST`, `_layout`, `_error`, `_404`) execute asynchronously,
so you can call `ob:db`, `http.fetch`, `ob:mail`, and `ob:queue` directly inside them.

---

## Component (`ob g component`)

Creates a reusable UI component with separated logic, markup, and scoped styles under
`src/apps/<app>/components/<name>/`:

```bash
ob g component billing/badge
```

Generated files:
- `src/apps/billing/components/badge/badge.tyl`
- `src/apps/billing/components/badge/badge.html`
- `src/apps/billing/components/badge/badge.css`

---

## Model (`ob g model`)

Generates an `ob:db` model, a dialect-aware SQL migration (SQLite, PostgreSQL, or MySQL based on
`config.toml`), and a test file in one step:

```bash
ob g model Post title:string:required slug:string:required:unique views:integer published:boolean
```

### Field Syntax

Each field follows `name:type[:required][:unique]`:

| Type | SQLite | PostgreSQL | MySQL |
| :--- | :--- | :--- | :--- |
| `string` | `TEXT` | `TEXT` | `VARCHAR(255)` |
| `integer` | `INTEGER` | `BIGINT` | `BIGINT` |
| `real` | `REAL` | `DOUBLE PRECISION` | `DOUBLE` |
| `boolean` | `INTEGER` | `BOOLEAN` | `TINYINT(1)` |
| `datetime` | `TEXT` | `TIMESTAMP` | `DATETIME` |
| `blob` | `BLOB` | `BYTEA` | `LONGBLOB` |

Modifiers:
- `:required` adds `NOT NULL`.
- `:unique` adds a `UNIQUE` constraint.

---

## Resource (`ob g resource`)

Generates a declarative `resources/<name>.toml` together with its model, CRUD routes, validation,
migration, test suite, and route registration in `src/app.tyl`:

```bash
# SQL-backed resource (default, ob:db)
ob g resource post title:string:required body:string:required

# MongoDB-backed resource (ob:mongo)
ob g resource event kind:string:required --store mongo
```

Edit `resources/<name>.toml` afterwards (to add `[membership]`, `expires_in`, `references`,
`hidden`, `readonly`, or `one_of`) and keep generated files in sync with:

```bash
ob resource diff
ob resource apply
```

See the dedicated **[Resources (`ob g resource`)](resources.md)** guide for the full TOML schema,
memberships, expiry pruning, and diff/apply workflow.

---

## Authentication (`ob g auth`)

Scaffolds a complete, production-hardened authentication module:

```bash
ob g auth
```

Includes:
- `Users` model and migration with Argon2id password hashing (`ob:crypto`) and automatic rehashing
  when parameters upgrade.
- Login, registration, and logout handlers with CSRF protection, 128-character password bounds, and
  `password_hash` stripped from `ctx.user`.
- Signed session cookie / JWT middleware ready to attach to protected route groups.

---

## Migration (`ob g migration`)

Creates the next numbered SQL migration in `migrations/` with both `-- +migrate Up` and
`-- +migrate Down` sections:

```bash
ob g migration add_due_date_to_tasks
```

Apply, inspect, or roll back migrations with:

```bash
ob db migrate
ob db status
ob db rollback --steps 1
```

To generate a migration automatically by diffing your `conn:table(...)` models against the live
database, use `ob db migrate --generate`.

---

## Locale Catalogue (`ob g locale`)

Publishes a built-in message catalogue into `locales/<language>.toml` so you can customize
validation and error messages for `ob:i18n`:

```bash
ob g locale pt-BR
ob g locale es
```

`en` and `pt-BR` ship fully translated; any other language tag starts from the English catalogue
ready for translation.

---

## Icon (`ob g icon`)

```bash
ob g icon bell              # outline style
ob g icon bell --solid      # solid style: icon-bell-solid
```

Copies the icon to `public/icons/bell.svg`, adds `.icon-bell` to `public/icons/icons.css` (created on the first
run) and prints how to use it:

```html
<link rel="stylesheet" href="{{ asset('icons/icons.css') }}" />
<span class="icon icon-bell"></span>
```

The icon takes the text colour and a size of `1.25em`; set `font-size` or `width`/`height` to change it. Running the
command again changes nothing. A name that does not exist lists the nearest ones. The set is
[Heroicons](https://github.com/tailwindlabs/heroicons) 2.2.0 (324 icons, 24 px, outline and solid), MIT licensed; the
licence text is copied to `public/icons/LICENSE-heroicons` with the first icon.

## Custom CLI Command (`ob g command`)

Creates a project-specific command in `src/commands/<name>.tyl` (inspired by Laravel Artisan):

```bash
ob g command sync_invoices
ob cmd sync_invoices
```

Custom commands have full access to `config.toml`, `ob:db`, `ob:queue`, `ob:cli`, and `@src/`
path aliases.

---

## Next Steps

- Deep dive into declarative CRUD scaffolding in **[Resources (`ob g resource`)](resources.md)**.
- Learn how `ob run --watch`, `ob console`, and the dev profiler work together in
  **[Developer Experience (DX)](../runtime/dx.md)**.
