# Quickstart

> **Want the whole path?** [Your First API](../guides/first-api.md) goes from `ob init` to a running production binary on one page.

Create and run your first Orbita project in under a minute.

## 1. Initialize a new project

```bash
mkdir my-app && cd my-app
ob init my-app
```

`ob init` generates:

- `ob.toml` — project manifest for dependencies, scripts, and embedded assets (`[embed]`).
- `src/main.tyl` — starter entry point written in TypeLua.
- Appends `.ob/` to `.gitignore` if one exists.

## 2. Run your code

```bash
ob run src/main.tyl
```

## 3. Use the built-in `ob:*` standard library

Update `src/main.tyl` to use JSON and bundled SQLite:

```lua
local json = require("ob:json")
local sqlite = require("ob:sqlite")

local db = sqlite.open(":memory:")
db:exec("CREATE TABLE tasks (id INTEGER PRIMARY KEY, title TEXT)")
db:exec("INSERT INTO tasks (title) VALUES (?)", { "Explore Orbita" })

local rows = db:query("SELECT id, title FROM tasks")
print(json.encode_pretty(rows))
db:close()
```

Run with hot reload (`--watch`):

```bash
ob run src/main.tyl --watch
```

## 4. Fullstack Web App (`--web`)

Scaffold a complete fullstack web application with `ob:router`, `config.toml`, paired `.tyl` + `.html` templates, and `public/` assets:

```bash
ob init my-web-app --web
cd my-web-app

# Generate modular apps, routes, components, and SQL migrations
ob g app tasks
ob g route tasks/index
ob g component tasks/task_card
ob g migration create_tasks

# Or generate a model, its migration and a test in one go
ob g model Task title:string:required done:boolean

# Run migrations and start the dev server with Live Reload
ob db migrate
ob run --watch --allow-net --allow-read=. --allow-write=storage src/main.tyl
```

### JSON REST API Only (`--api`)

Building a backend JSON API without HTML templates or static files? Use `--api` (just like `rails new --api`):

```bash
ob init my-api --api
cd my-api
ob run dev
```

Generated project structure:

```text
my-api/
├── ob.toml                      # Project manifest, scripts (dev/test), and [embed]
├── config.toml                  # Runtime config ([server] host/port, [database] path/url)
├── .gitignore
└── src/
    ├── main.tyl                 # Server entrypoint (calls http.serve(app:handler()))
    ├── app.tyl                  # Wires middlewares (CORS, Security Headers, Rate Limit), /api/health & /api/v1/token (JWT)
    └── apps/
        └── items/               # Modular API domain (Django/Laravel-style)
            ├── model.tyl        # ob:db table definition (SQLite, Postgres, or MySQL)
            ├── routes.tyl       # REST endpoints: GET/POST /api/v1/items, GET/DELETE /api/v1/items/:id
            └── items_test.tyl   # Fast in-process API tests (`ob test`)
```

- **Why `src/app.tyl` + `src/main.tyl`?** Separating app construction (`create_app()`) from `http.serve(...)` lets `items_test.tyl` run full HTTP requests in-process via `app:handle(...)` with zero port binding.
- **No HTML overhead:** skips `public/`, `.html` templates, and form CSRF middleware — shipping CORS, Rate Limiting, Security Headers, and HS256 JWT (`ob:auth`) ready out of the box.

### Anatomy of a Module (`src/apps/<name>/`)

Both `--web` and `--api` projects organize features into self-contained **domain modules** (like Django Apps) inside `src/apps/`. Generate a new one anytime with `ob g app <name>`:

| File / Folder | Purpose |
| :--- | :--- |
| `model.tyl` | Declares `ob:db` tables & queries for this domain and returns the table/model directly. |
| `routes/` or `routes.tyl` | HTTP endpoints — paired `.tyl` + `.html` files for `--web` (`app:mount(...)`), or programmatic JSON handlers for `--api`. |
| `service.tyl` *(optional)* | Business rules, transactions, and orchestration shared across routes and background jobs. |
| `components/` *(optional)* | Reusable UI components (`.tyl` + `.html` + `.css`) for `--web` apps (`ob g component`). |
| `middleware.tyl` *(optional)* | Domain-specific guards (auth, tenant checks, policies). |
| `*_test.tyl` | Co-located tests discovered automatically by `ob test`. |

> For TypeLua file-level `require()` / exports, see [Functions & Modules](../typelua/functions-and-modules.md). For scaling multi-app projects with strict layer boundaries, see [Modular Monolith & Layered Architecture](../guides/modular-architecture.md).

### Standalone Terminal CLI (`--cli`)

Build a compiled terminal tool with subcommands, flags, tables, boxes, and interactive prompts (`ob:cli`):

```bash
ob init my-tool --cli
cd my-tool
ob run --allow-read=. src/main.tyl -- greet --name Orbita
ob build src/main.tyl --compile --allow-read=. -o dist/my-tool
```

See [`ob:cli` & Custom Commands (`ob cmd`)](../stdlib/cli.md) for the full terminal UI API and Laravel Artisan-style project commands.

## 5. Next Steps

- Build modular fullstack apps with the [Meta-Framework (`ob:router`)](../fullstack/meta-framework.md).
- Learn about [Database (`ob:db`) & Migrations](../stdlib/db.md) and [Caching (`ob:cache`)](../stdlib/cache.md).
- Configure environments cleanly with [`ob:config` & `config.toml`](../stdlib/config.md).
- Learn about [Security Permissions](../runtime/permissions.md) (`--allow-*`).
- Package your app into a single binary with [`ob build --compile`](../tooling/build-compile.md).
