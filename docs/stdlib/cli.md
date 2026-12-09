# `ob:cli`, Custom Commands (`ob cmd`) & `--cli` Projects

Build polished terminal tools and Laravel Artisan-style project commands directly in **TypeLua**, with zero external dependencies — and compile standalone CLI tools into a single binary with `ob build --compile`.

---

## 1. Standalone CLI Projects (`ob init --cli`)

```bash
ob init my-tool --cli
cd my-tool

# Run during development
ob run --allow-read=. src/main.tyl -- greet --name Orbita

# Compile into a standalone binary
ob build src/main.tyl --compile --allow-read=. -o dist/my-tool
./dist/my-tool greet --name Orbita --shout
```

Generated structure:

```text
my-tool/
├── ob.toml
└── src/
    ├── main.tyl               # CLI entrypoint (subcommands, flags, --help, --version)
    ├── commands/
    │   └── greet.tyl          # Example command handler
    └── cli_test.tyl           # Automated tests (`ob test`)
```

---

## 2. Custom Commands in Web & API Projects (`ob cmd`)

Inspired by **Laravel Artisan** and **Symfony Console**, any `.tyl` file inside `src/commands/` becomes a runnable project command:

```bash
# Generate a new custom command
ob g command users:prune

# List all custom commands in src/commands/
ob cmd

# Execute with flags
ob cmd users:prune --dry-run
```

Custom commands have full access to `@src/...`, `ob:db`, `ob:cache`, `ob:mail`, and `ob:cli`.

---

## 3. `ob:cli` API Reference

```lua
local cli = require("ob:cli")
```

### Subcommand Parser (`cli.new`)

```lua
local app = cli.new("ops", "1.0.0", "Deployment & maintenance CLI")

app:command("users:prune", "Remove inactive users", {
    { name = "days", flag = "--days", short = "-d", type = "number", default = 30, description = "Inactivity threshold" },
    { name = "dry_run", flag = "--dry-run", type = "boolean", default = false, description = "Preview changes" },
}, function(args, io)
    io.title("User Pruning")
    io.table({ "Setting", "Value" }, {
        { "Days", args.days },
        { "Dry Run", args.dry_run },
    })
    if io.confirm("Continue?", false) then
        io.success("Pruned inactive users!")
    end
end)

app:run() -- automatically reads ob.args, handles --help & --version
```

### Terminal UI Helpers (Charm & SymfonyStyle Inspired)

Available on the `io` object passed to command handlers **and** directly on `cli.*`:

| Helper | Description |
| :--- | :--- |
| `io.title(text)` | Bold styled section heading with underline |
| `io.info(msg)` / `io.success(msg)` / `io.warn(msg)` / `io.error(msg)` | Colored status lines (`ℹ`, `✓`, `⚠`, `✖`) |
| `io.box(title, body)` | Rounded Unicode bordered box (Lipgloss-style) |
| `io.table(headers, rows)` | Auto-aligned Unicode table (Symfony Console-style) |
| `io.progress(current, total, label?)` | Inline progress bar (`[████████░░░░] 67%`) |
| `io.ask(prompt, default?)` | Interactive text prompt |
| `io.confirm(prompt, default?)` | Interactive `[y/N]` or `[Y/n]` confirmation |
| `io.choose(prompt, options)` | Numbered selection menu |

---

## Designing Production CLI Tools with `ob:cli`

When building a standalone CLI (`ob init my-tool --cli`), follow these conventions so your binary feels like a native Go/Rust tool:

1. **Separate command handlers into `src/commands/`**: Keep `src/main.tyl` as a clean manifest of subcommands and flags, importing handlers via `@src/commands/<name>`.
2. **Make commands testable**: Return a value (or structured table) from your command handlers so `ob test` can invoke `app:run({ "hash", "--file=ob.toml" })` directly and assert the result without scraping stdout.
3. **Bake minimal permissions into the binary**: Pass `--allow-read=.` / `--allow-net=...` to `ob build --compile` so end users simply run `./my-tool` without passing permission flags.

**See also:** [Tutorial: Build a Standalone CLI](../guides/cli-tutorial.md) · [Single-File Binary & Embed](../tooling/build-compile.md)
