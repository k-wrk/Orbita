# Formatting, Linting & Editor Integration (`ob fmt`, `ob lint`, `ob lsp`)

Orbita ships built-in code quality tools and a Language Server Protocol (LSP) backend so large teams maintain consistent style and catch bugs before deploy.

---

## `ob fmt` — Code Formatter

Formats `.lua`, `.tyl`, `.luax`, and `.tylx` files with consistent 4-space indentation, LF line endings, trimmed trailing whitespace, and a single trailing newline:

```bash
# Format the entire project
ob fmt

# Format specific files or folders
ob fmt src/apps/billing

# CI check mode (exits with status 1 if any file needs formatting)
ob fmt --check
```

---

## `ob lint` — Syntax & Static Linter

`ob lint` parses every `.lua`, `.tyl`, `.luax`, `.tylx`, and `.html` template file through Orbita's real Luau parser and HTML template compiler, reporting syntax errors and static warnings:

```bash
ob lint
ob lint src/
```

Checks performed:
- **E001:** Invalid `@if` / `@for` / `{{ }}` syntax in Orbita `.html` templates.
- **E002:** Luau / TypeLua / LuaX parse or transpilation errors.
- **W001:** Trailing whitespace.
- **W002:** Discouraged `loadstring()` calls in production code.

### Recommended CI Step (GitHub Actions)

```yaml
- name: Format & Lint
  run: |
    ob fmt --check
    ob lint
    ob test
```

---

## `ob lsp` — Language Server Protocol

Start Orbita's built-in stdio JSON-RPC 2.0 Language Server:

```bash
ob lsp
```

Features:
- Real-time diagnostics (`textDocument/publishDiagnostics`) on file open and edit for `.tyl`, `.luax`, `.lua`, and `.html` templates.
- Module completions for all 16 `ob:*` stdlib modules (`ob:http`, `ob:router`, `ob:db`, `ob:sqlite`, `ob:cache`, `ob:log`, `ob:queue`, `ob:cron`, `ob:json`, `ob:crypto`, etc.).

---

## VS Code Extension (`editors/vscode-orbita/`)

The repository includes a ready-to-use VS Code extension in `editors/vscode-orbita/` with:
- TextMate syntax highlighting for `.tyl`, `.luax`, and `.tylx` (including TypeLua types, `ob:*` modules, and JSX tags).
- HTML grammar injection highlighting `@if`, `@for`, `@empty`, `{{ expr }}`, `:attr`, and `@click` inside `.html` files.
- Code snippets (`ob-router`, `ob-cache`, `ob-queue`).

### Installing Locally in VS Code

```bash
ln -s "$(pwd)/editors/vscode-orbita" "$HOME/.vscode/extensions/k-wrk.orbita-lang"
```

Reload VS Code (`Cmd+Shift+P` → **Developer: Reload Window**) to activate highlighting and snippets immediately.
