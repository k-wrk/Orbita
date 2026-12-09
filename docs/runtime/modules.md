# Module Resolution & Path Aliases

## Introduction

Orbita provides a deterministic, fast module loader for TypeLua (`.tyl`), Lua (`.lua`), and LuaX (`.luax`) files — with **built-in `@src/` aliases**, **custom `[paths]` in `ob.toml`**, and **in-memory module loading** for single-file compiled binaries.

Every module executes **once** on its first `require(...)` call and its return value is cached in the VM for the lifetime of the process (and automatically reloaded when files change in `--watch` mode).

---

## Resolution Order

When you call `require(specifier)`, Orbita resolves it in this exact order:

1. **Built-in Standard Library (`ob:*`)**: e.g. `require("ob:db")`, `require("ob:router")`, `require("ob:auth")`, `require("ob:cache")`, `require("ob:cli")`.
2. **Built-in `@src/` Alias**: `require("@src/app")` always resolves to `<project_root>/src/app.tyl` (or `.lua` / `.luax` / `init.tyl`).
3. **Custom `[paths]` Aliases in `ob.toml`**: e.g. `require("@auth/model")` → `src/apps/auth/model.tyl`.
4. **Relative Paths (`./` and `../`)**: resolved relative to the directory of the calling file (e.g. `require("./rules")`, `require("../shared/format")`).
5. **Installed Packages (`.ob/packages/<alias>`)**: dependencies installed from GitHub via `ob add` / `ob install`.
6. **Project-Root Paths**: e.g. `require("src/app")`.

---

## Eliminating `../../../` with `@src/` and `[paths]`

Deeply nested route files (`src/apps/issues/routes/issues/[id].tyl`) shouldn't need fragile relative imports like `require("../../../../auth/model")`.

### Built-In `@src/` Alias (Zero Config)
`@src/` works out of the box in every Orbita project:

```lua
local create_app = require("@src/app")
local helpers    = require("@src/shared/helpers")
```

### Custom Feature Aliases in `ob.toml`
Declare one alias per feature module under `[paths]` in `ob.toml`:

```toml
# ob.toml
[paths]
"@auth"    = "src/apps/auth"
"@issues"  = "src/apps/issues"
"@billing" = "src/apps/billing"
"@shared"  = "src/shared"
```

Then import cleanly from anywhere — routes, services, tests, or `src/commands/` CLI scripts:

```lua
local Users        = require("@auth/model")
local IssueService = require("@issues/service")
```

---

## File Extensions & Directory Modules

You never need to include the `.tyl` extension in `require(...)`. For any module path `foo/bar`, Orbita probes in order:
1. `foo/bar.tyl`
2. `foo/bar.luax`
3. `foo/bar.lua`
4. `foo/bar/init.tyl`
5. `foo/bar/init.lua`

---

## Works Identically in Compiled Binaries (`ob build --compile`)

When you bundle your application into a standalone executable with `ob build --compile`, Orbita packs your entire `src/` tree and `[paths]` map into the binary. Every `@src/`, `@feature/`, and relative `require()` resolves directly from memory with zero disk I/O.
