# Installation

Install **Orbita (`ob`)** in seconds on macOS, Linux, or Windows.

## 1. Quick Installer (macOS & Linux — Recommended)

Downloads the precompiled binary for your platform into `~/.local/bin/ob` (no Rust toolchain required):

```bash
curl -fsSL https://k-wrk.github.io/Orbita/install.sh | sh
ob --version
```

You can pin a specific version or install directory:

```bash
ORBITA_VERSION=v0.5.0 ORBITA_INSTALL_DIR=/usr/local/bin \
  curl -fsSL https://k-wrk.github.io/Orbita/install.sh | sh
```

## 2. Install via Cargo (macOS, Linux & Windows)

Requires Rust 1.85+ (Edition 2024):

```bash
cargo install --git https://github.com/k-wrk/Orbita.git
ob --version
```

## 3. Build from Source

```bash
git clone https://github.com/k-wrk/Orbita.git
cd Orbita
cargo install --path .
```

## 4. Editor Support (VS Code / Antigravity)

Install the official **`orbita-lang`** extension from Open VSX (`k-wrk.orbita-lang`) for TypeLua (`.tyl`), `.luax`, and `.html` directive syntax highlighting, `ob.toml` schema validation, snippets, and live **`ob lsp`** integration.
