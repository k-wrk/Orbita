# Module Resolution (`require`)

Orbita replaces traditional Lua `require()` with a modern, deterministic module resolver — **no `LUA_PATH` or `LUA_CPATH` configuration needed**.

## Resolution Order

When you call `require("target")`, Orbita resolves in this order:

1. **Module cache** — already loaded modules return their cached value.
2. **Built-in `ob:*` modules** — e.g., `require("ob:http")`, `require("ob:sqlite")`, `require("ob:fs")`.
3. **In-memory embedded bundle** — when running inside a compiled standalone binary (`ob build --compile`).
4. **Local project files** — project root and `src/`.
5. **Installed packages** — `.ob/packages/<alias>/` and `.ob/packages/<alias>/src/`.

## Automatic Extensions

For each candidate path, Orbita checks:

- `<name>.tyl`
- `<name>.lua`
- `<name>.luax`
- `<name>.tylx`
- `<name>/init.tyl`, `<name>/init.lua`, `<name>/init.luax`, `<name>/init.tylx`

## Examples

```lua
-- Built-in Rust stdlib module
local json = require("ob:json")

-- Built-in @src/ alias (no `../../` needed!)
local Posts = require("@src/apps/posts/model")

-- Local module in src/utils.tyl (or ./utils.lua)
local utils = require("utils")
local helper = require("./helpers/format")

-- Package installed in .ob/packages/router/
local router = require("router")
```

## Path Aliases (`@src/` & `[paths]` in `ob.toml`)

Avoid brittle relative paths like `require("../../../shared/errors")` with clean, TypeScript-style path aliases.

### Built-in `@src/` Alias (Zero Config)

Out of the box, `@src/` always maps to your project's `src/` directory — both in development (`ob run`) and inside compiled single-file binaries (`ob build --compile`):

```lua
local Posts = require("@src/apps/posts/model")
local Errors = require("@src/shared/errors")
```

### Custom `[paths]` in `ob.toml`

Define any custom aliases you want in `[paths]` inside `ob.toml`:

```toml
[paths]
"@src" = "src"
"@apps" = "src/apps"
"@posts" = "src/apps/posts"
"@shared" = "src/shared"
```

Then import directly from anywhere in your project:

```lua
local Posts = require("@posts/model")
local Errors = require("@shared/errors")
```
