# Quickstart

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

## 4. Next Steps

- Learn about [Security Permissions](../runtime/permissions.md) (`--allow-*`).
- Explore every built-in module in the [`ob:*` Standard Library](../stdlib/overview.md).
- Package your app into a single binary with [`ob build --compile`](../tooling/build-compile.md).
