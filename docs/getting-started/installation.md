# Installation

**Orbita (`ob`)** ships as a single Rust binary with zero external runtime dependencies — both the Luau VM and SQLite are compiled right in.

## Prerequisites

- **Rust / Cargo** (2024 edition, Rust 1.85+) when installing via `cargo install`.
- **macOS, Linux, or Windows**.

## Install via Cargo (Git)

```bash
cargo install --git https://github.com/k-wrk/Orbita.git
```

## Build from Source

```bash
git clone https://github.com/k-wrk/Orbita.git
cd Orbita
cargo install --path .
```

## Verify Installation

```bash
ob --version
ob --help
```

## Optional Environment Variables

| Variable | Description |
| :--- | :--- |
| `OB_CACHE_DIR` | Overrides the default global package cache directory (`~/.cache/ob`). |
| `GITHUB_TOKEN` | Personal access token used to fetch private GitHub repositories via `ob add` / `ob sync`. |
