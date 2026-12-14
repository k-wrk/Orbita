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

## Windows

The `curl … | sh` installer does not run on Windows. Pick one of these:

**One line in PowerShell.** It downloads the latest release, checks it against its published SHA-256,
installs `ob.exe` in `%USERPROFILE%\.orbita\bin` and adds that folder to your user `PATH`:

```powershell
irm https://k-wrk.github.io/Orbita/install.ps1 | iex
```

Set `ORBITA_VERSION` (a tag such as `v0.9.16`) or `ORBITA_INSTALL_DIR` first to choose another version or
folder. Open a new terminal afterwards. Native `ob-windows-arm64.zip` binaries are also published on
each release for Windows on ARM.

**Precompiled binary.** Download `ob-windows-x64.zip` (or `ob-windows-arm64.zip`) from the
[latest release](https://github.com/k-wrk/Orbita/releases/latest) and unzip it. Move `ob.exe` to a
folder of your own, for example `%USERPROFILE%\.orbita\bin`, and add that folder to your `PATH`
(Settings, System, About, Advanced system settings, Environment Variables). Open a new terminal and
check it:

```powershell
ob --version
```

Compare the zip with the `.sha256` file published next to it if you want to verify the download:

```powershell
Get-FileHash ob-windows-x64.zip -Algorithm SHA256
```

**Cargo.** With the Rust toolchain installed, `cargo install` (next section) works on Windows too.

**WSL.** Inside Windows Subsystem for Linux, use the macOS & Linux installer above.

---

## Install via Cargo (Rust)

If you have the Rust toolchain installed (`rustup`, **Rust 1.94.1 or newer**), you can download the
prebuilt release binary with `cargo-binstall` or compile from Git:

```bash
cargo binstall orbita-cli
# or build from source via Git:
cargo install --git https://github.com/k-wrk/Orbita.git
ob --version
```

Static Linux musl binaries (`ob-linux-x64-musl.tar.gz`) are also published on every release for
Alpine and distroless containers.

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
