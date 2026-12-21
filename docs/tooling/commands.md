# Scripts & Custom Commands (`ob run`)

## Overview

`ob run` is the single entry point for running TypeLua files, project scripts defined in `ob.toml`,
and custom project commands stored in `src/commands/`.

### List everything runnable

Run `ob run` with no arguments to list both `[scripts]` from `ob.toml` and every custom command in
`src/commands/`:

```bash
ob run
```

```text
Scripts in ob.toml (run with `ob run <name>`):

  dev    ob run src/main.tyl --watch
  test   ob test

Custom commands in src/commands/ (run with `ob run <name> [flags]`):

  sync_invoices  src/commands/sync_invoices.tyl
  users_prune    src/commands/users_prune.tyl
```

---

## Resolution Order

When you run `ob run <target> [flags...] [args...]`, Orbita resolves `<target>` in this order:

1. **File path** — if `<target>` ends with `.tyl`, `.lua`, `.luax`, `.tylx`, or exists as a file on disk.
2. **Script in `ob.toml`** — if `<target>` matches a key under `[scripts]`.
3. **Custom command in `src/commands/`** — looks up `src/commands/<name>.tyl` (or `.lua`), normalizing `:` and `-` to `_` (or nested `src/commands/<ns>/<name>.tyl`).

Any extra `--flags` and positional arguments after `<target>` are forwarded directly to the script or command.

---

## Defining Project Scripts (`ob.toml`)

Add shell shortcuts under `[scripts]` in `ob.toml`:

```toml
[scripts]
dev     = "ob run src/main.tyl --watch"
test    = "ob test"
migrate = "ob db migrate"
```

Run them by name:

```bash
ob run dev
ob run test --filter auth
```

---

## Creating Custom Project Commands (`src/commands/`)

Generate a new command with `ob g command <name>`:

```bash
ob g command sync_invoices
```

This creates `src/commands/sync_invoices.tyl`. You can access `config.toml`, `ob:db`, `ob:queue`,
`@src/` aliases, raw arguments via `ob.args`, or structured flags and terminal UI via `ob:cli`:

```lua
-- src/commands/sync_invoices.tyl
local cli = require("ob:cli")
local db  = require("ob:db")

local app = cli.new("sync_invoices", "1.0.0", "Sync pending invoices")

app:command("run", "Process pending invoices", {
    { name = "dry_run", flag = "--dry-run", type = "boolean", default = false },
    { name = "limit",   flag = "--limit",   type = "integer", default = 50 },
}, function(args, io)
    io.title("Invoice Sync")
    io.info(`Limit: {args.limit}, dry-run: {args.dry_run}`)
    io.success("Done.")
end)

app:run()
```

Execute it directly with `ob run`, passing flags and arguments naturally:

```bash
ob run sync_invoices run --dry-run --limit=25
```

*(Note: `ob cmd <name>` remains supported as an alias for `ob run <name>`.)*

---

## Next Steps

- Build rich interactive terminal UIs (`box`, `table`, `progress`, `ask`, `confirm`, `choose`) in
  **[`ob:cli`](../stdlib/cli.md)**.
- See all built-in code generators in **[Code Generators (`ob g`)](generators.md)**.
