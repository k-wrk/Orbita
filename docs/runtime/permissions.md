# Permissions & Sandbox

## Introduction

By default, TypeLua scripts executed with `ob run` or `ob eval` run inside a **zero-trust capability sandbox** inspired by Deno. A script cannot read your filesystem, write files, open network sockets, read secret environment variables, or spawn subprocesses unless you explicitly grant those capabilities.

This gives you two huge wins:
1. **Safe third-party code & scripts**: Running an untrusted utility script can't silently exfiltrate `~/.ssh/id_rsa` or `AWS_SECRET_ACCESS_KEY`.
2. **Explicit least-privilege production binaries**: When compiling with `ob build --compile`, only the exact paths, hosts, and env vars your app needs are baked into the executable.

---

## Two Ways to Grant Permissions

### 1. Declaratively in `ob.toml` (Recommended for Projects)
Define your project's required capabilities once under `[permissions]` in `ob.toml`:

```toml
# ob.toml
[permissions]
read  = ["."]
write = ["storage", "public"]
net   = ["127.0.0.1:3000", "0.0.0.0:3000", "api.stripe.com"]
env   = ["APP_ENV", "APP_SECRET", "DATABASE_URL", "PORT"]
# run = ["git"]
# allow_all = false
```

Now `ob run src/main.tyl`, `ob test`, `ob repl`, and `ob build --compile` automatically honor those permissions with zero extra flags.

### 2. Explicitly via CLI Flags (Overrides `ob.toml`)
Pass granular flags on any command (any explicit flag overrides `[permissions]` in `ob.toml` for that run):

| Flag | Scoped Example | Allows |
| :--- | :--- | :--- |
| `--allow-read` | `--allow-read=src,storage` | Reading files, templates, SQLite DBs, and directories |
| `--allow-write` | `--allow-write=storage` | Writing files, SQLite DBs, uploads, and cache files |
| `--allow-net` | `--allow-net=127.0.0.1:3000,api.github.com` | Binding HTTP servers, PostgreSQL/MySQL/Redis sockets, and `http.fetch()` |
| `--allow-env` | `--allow-env=PORT,DATABASE_URL` | Reading environment variables via `ob:env` |
| `--allow-run` | `--allow-run=git,convert` | Spawning external subprocesses via `ob:process` |
| `-A` / `--allow-all` | `ob run -A src/main.tyl` | Grants all capabilities (convenient for local scripts & quick debugging) |

---

## What Happens When a Permission Is Denied?

If code attempts an unpermitted action (for example, opening `storage/app.db` without read access), Orbita stops immediately and prints a **Rust-style diagnostic** pinpointing the exact file, line, and flag needed:

```text
error[PermissionError]: permission denied: read access to 'storage/app.db'. Run again with `--allow-read` or `-A`
  --> src/apps/auth/model.tyl:2
   |
 1 | local db = require("ob:db")
 2 | local conn = db.default()
   | ^^^^^^^^^^^^^^^^^^^^^^^^^ permission denied: read access to 'storage/app.db'
```

---

## Baking Permissions into Compiled Binaries

When you compile a standalone executable with `ob build --compile`, Orbita embeds the resolved permissions (from `[permissions]` in `ob.toml` or CLI flags) directly into the binary so end-users or servers simply run `./dist/my-app` without passing flags:

```bash
# Uses [permissions] from ob.toml automatically
ob build src/main.tyl --compile -o dist/my-app

# Or override explicitly for a restricted container build
ob build src/main.tyl --compile \
  --allow-read=storage,config.toml \
  --allow-write=storage \
  --allow-net=0.0.0.0:3000,postgres:5432 \
  --allow-env=APP_ENV,APP_SECRET,DATABASE_URL,PORT \
  -o dist/my-app
```
