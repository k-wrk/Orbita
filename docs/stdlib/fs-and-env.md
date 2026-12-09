# Filesystem, Paths, Environment & Processes

## Introduction

Orbita exposes clean, sandboxed system primitives across four lightweight modules: **`ob:fs`**, **`ob:path`**, **`ob:env`**, and **`ob:process`**. Every sensitive operation enforces Orbita's capability permissions (declared in `ob.toml` under `[permissions]` or via CLI flags).

---

## `ob:fs` — Sandboxed Filesystem

| Function | Permission | Description |
| :--- | :--- | :--- |
| `fs.read_file(path)` | `--allow-read` | Reads a UTF-8 file into a string. |
| `fs.write_file(path, content)` | `--allow-write` | Writes text to a file (creates parent directories automatically). |
| `fs.exists(path)` | `--allow-read` | Returns `true` if the path exists on disk. |
| `fs.read_dir(path)` | `--allow-read` | Returns a 1-indexed array of entry names inside a directory. |
| `fs.mkdir(path)` | `--allow-write` | Recursively creates directories (`mkdir -p`). |
| `fs.remove(path)` | `--allow-write` | Removes a file or directory recursively. |
| `fs.stat(path)` | `--allow-read` | Returns `{ size, is_file, is_dir }`. |

```lua
local fs = require("ob:fs")

fs.write_file("storage/exports/report.txt", "Orbita Daily Summary\n")
if fs.exists("storage/exports/report.txt") then
    local meta = fs.stat("storage/exports/report.txt")
    print(`Report size: {meta.size} bytes`)
    print(fs.read_file("storage/exports/report.txt"))
end
```

---

## `ob:path` — Cross-Platform Path Helpers

Pure string/path utilities requiring **no permissions**:

```lua
local path = require("ob:path")

local full = path.join("storage", "uploads", "avatar.png")
print(full)                --> "storage/uploads/avatar.png"
print(path.dirname(full))  --> "storage/uploads"
print(path.basename(full)) --> "avatar.png"
print(path.ext(full))      --> "png"
```

---

## `ob:env` — Environment Variables (with `.env` Fallback)

`ob:env` resolves variables using Orbita's strict precedence: **real OS environment variables first**, falling back to the project's **`.env`** file (if present) without ever overwriting OS values.

| Function | Permission | Description |
| :--- | :--- | :--- |
| `env.get(key)` | `--allow-env` | Returns the value of `key` (OS → `.env`) or `nil`. |
| `env.all()` | `--allow-env` | Returns a table of all variables (`.env` overlaid with OS env). |
| `env.cwd()` | `--allow-read` | Returns the current working directory path. |

```lua
local env = require("ob:env")

local app_env = env.get("APP_ENV") or "development"
print(`Running in {app_env} from {env.cwd()}`)
```

---

## `ob:process` — CLI Arguments & Subprocesses

`ob:process` lets CLI tools and custom commands inspect arguments, invoke external tools (`git`, `docker`, `ffmpeg`), and control exit codes:

- `process.args` — Array of extra CLI arguments passed to the script.
- `process.exec(cmd, args?)` *(requires `--allow-run`)* — Runs a command without shell injection (arguments are passed directly to `execve`) and returns `{ code, ok, stdout, stderr }`.
- `process.exit(code?)` — Terminates the process immediately with `code` (default `0`).

```lua
local process = require("ob:process")

local res = process.exec("git", { "rev-parse", "--short", "HEAD" })
if not res.ok then
    print("git failed:", res.stderr)
    process.exit(1)
end

local sha = res.stdout:gsub("%s+$", "")
print(`Current commit: {sha}`)
```

!!! tip "Safe by Design Against Command Injection"
    Because `process.exec(cmd, args)` passes `args` as an explicit array directly to the OS instead of spawning `/bin/sh -c`, untrusted values cannot inject `; rm -rf /` shell metacharacters.
