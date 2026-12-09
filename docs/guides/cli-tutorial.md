# Tutorial: Build a Standalone Terminal CLI (`--cli`)

Because Orbita compiles TypeLua into a **single standalone executable**, it is an ideal platform for developer tools, ops scripts, and internal CLIs — combining the simplicity of Lua with native Charm/SymfonyStyle terminal UI (`ob:cli`).

---

## Step 1: Scaffold the CLI Project

```bash
ob init ops-cli --cli
cd ops-cli
```

Your project layout stays minimal and clear:

```text
ops-cli/
├── ob.toml
└── src/
    ├── main.tyl          # Command & flag registry
    ├── commands/
    │   └── ops.tyl       # Command handlers
    └── cli_test.tyl      # Automated tests
```

---

## Step 2: Implement Subcommands with Rich Terminal UI

Edit `src/commands/ops.tyl`:

```lua
local crypto = require("ob:crypto")
local fs = require("ob:fs")

local M = {}

function M.status(args, io)
    io.title("Orbita Ops — System Status")
    io.box("Environment", "Orbita: " .. ob.version .. "\nEnv: " .. (args.env or "local"))
    io.table({ "Component", "Status" }, {
        { "TypeLua VM", "ONLINE" },
        { "ob:cli UI", "READY" },
    })
    io.success("All checks passed.")
end

function M.hash_file(args, io)
    local target = args._[1] or args.file or "ob.toml"
    local content = fs.read_file(target)
    local digest = crypto.sha256(content)
    io.box("SHA-256 Digest", "File: " .. target .. "\nHash: " .. digest)
    return digest
end

function M.deploy(args, io)
    local steps = args.steps or 5
    io.title("Deploying to " .. (args.target or "production"))
    for i = 1, steps do
        io.progress(i, steps, "Step " .. tostring(i) .. "/" .. tostring(steps))
    end
    io.success("Deploy finished!")
end

function M.wizard(_, io)
    io.title("Release Wizard")
    local env_name = io.choose("Target environment:", { "staging", "production" })
    local tag = io.ask("Release tag", "v1.0.0")
    if io.confirm("Deploy " .. tag .. " to " .. env_name .. "?", false) then
        io.success("Triggered " .. tag .. " -> " .. env_name)
    else
        io.warn("Cancelled.")
    end
end

return M
```

---

## Step 3: Register Subcommands & Flags in `src/main.tyl`

```lua
local cli = require("ob:cli")
local ops = require("@src/commands/ops")

local app = cli.new("ops", "0.1.0", "Standalone Ops CLI built with Orbita")

app:command("status", "Show styled runtime status", {
    { name = "env", flag = "--env", short = "-e", type = "string", default = "local" },
}, ops.status)

app:command("hash", "Compute SHA-256 hash of a file", {
    { name = "file", flag = "--file", short = "-f", type = "string", default = "ob.toml" },
}, ops.hash_file)

app:command("deploy", "Run a multi-step deploy with progress bar", {
    { name = "target", flag = "--target", short = "-t", type = "string", default = "production" },
    { name = "steps", flag = "--steps", type = "number", default = 5 },
}, ops.deploy)

app:command("wizard", "Interactive release wizard", ops.wizard)

app:run()
```

Run during development:

```bash
ob run --allow-read=. src/main.tyl -- --help
ob run --allow-read=. src/main.tyl -- status --env=staging
ob run --allow-read=. src/main.tyl -- hash --file=ob.toml
ob run --allow-read=. src/main.tyl -- wizard
```

---

## Step 4: Compile & Distribute as a Single Binary

Bake the required permissions directly into the executable so end users can run `./dist/ops` anywhere with zero runtime installed:

```bash
ob build src/main.tyl --compile --allow-read=. --allow-env -o dist/ops
./dist/ops status --env=production
```

**See also:** [`ob:cli` Reference](../stdlib/cli.md) · [Testing Deep Dive](testing-guide.md)
