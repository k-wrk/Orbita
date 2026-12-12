# Installation

## Introduction

**Orbita (`ob`)** is distributed as a **single, self-contained native binary** with zero external runtime dependencies. You don't need Node.js, Lua, LuaRocks, Python, or system SQLite/OpenSSL libraries installed — everything (the TypeLua JIT VM, Hyper HTTP/2 server, SQLite/Postgres/MySQL drivers, template compiler, JS Island compiler, and LSP server) ships inside one fast executable.

---

## One-Line Installer (macOS & Linux — Recommended)

Install the latest precompiled binary directly into `~/.local/bin/ob`:

```bash
curl -fsSL https://k-wrk.github.io/Orbita/install.sh | sh
```

Make sure `~/.local/bin` is on your `PATH`, then verify the installation:

```bash
ob --version
```

---

## Install via Cargo (Rust)

If you have the Rust toolchain installed (`rustup`, **Rust 1.94.1 or newer**), you can install or update `ob` directly from Git:

```bash
cargo install --git https://github.com/k-wrk/Orbita.git
ob --version
```

### Build from Source

```bash
git clone https://github.com/k-wrk/Orbita.git
cd Orbita
cargo install --path .
```

---

## Editor Support (VS Code & Antigravity)

Orbita includes a built-in **Language Server (`ob lsp`)** providing diagnostics, hover info, go-to-definition, and completions for `.tyl` files.

Install the official **Orbita Language Extension** (`orbita-lang`) in VS Code, Cursor, or Antigravity for:
- Full syntax highlighting for **`.tyl`**, **`.luax`**, and **`.html`** templates (`@if`, `@for`, `{{ }}`, `:attr`, `@event`).
- Automatic connection to `ob lsp` with zero manual configuration.
- Built-in code formatting (`ob fmt`) and linting (`ob lint`).

---

## Verify Your Setup

Run a quick TypeLua one-liner to confirm everything works:

```bash
ob eval 'local name: string = "Orbita"; print(`Ready to build with {name}!`)'
```

---

## Next Steps

- Create your first **Web App (`--web`)**, **JSON API (`--api`)**, or **CLI tool (`--cli`)** in the **[Quickstart](quickstart.md)**.
- Learn how `ob.toml` manages scripts, aliases, and permissions in **[Project Manifest (`ob.toml`)](manifest.md)**.
