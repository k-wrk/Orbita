# Formatting, Linting & LSP

## Introduction

Consistent code style and instant editor feedback shouldn't require configuring ESLint, Prettier, and three separate language servers. **Orbita** ships with a built-in **formatter (`ob fmt`)**, **linter (`ob lint`)**, and **Language Server (`ob lsp`)** inside the single `ob` binary.

---

## Formatting Code (`ob fmt`)

Format all `.tyl`, `.lua`, and `.luax` files in your project (or a specific path):

```bash
# Format the entire project in place
ob fmt

# Format a single directory or file
ob fmt src/apps/issues/

# Check formatting in CI without modifying files (exits non-zero if unformatted)
ob fmt --check
```

---

## Static Linting (`ob lint`)

Catch syntax errors, unused variables, accidental globals, and style issues before running your app:

```bash
# Lint all TypeLua files in the project
ob lint

# Lint a specific path
ob lint src/apps/billing/
```

Warnings you may see: `W001` raw `{{{ }}}` interpolation (not escaped), `W002` a component returning
markup as a plain string (escaped when rendered), `W003` a signing secret written as a string
literal in code (use `APP_SECRET`).

The sharp-edge rules catch code that looks right, runs, and does something else:

| Code | Finds | Use instead |
|---|---|---|
| `W004` | a hand-written `?v=` on a local `href`/`src` | `{{ asset('name') }}` |
| `W005` | `Model:delete(id)`, or `:delete()` with no `:where(...):exec()` after it | `Model:destroy(id)` for one row |
| `W006` | `@for (t of items)` where the loop variable is also a template global (`t`, `ctx`, `asset`, `flash`...) | another name |
| `W007` | the same key twice in one table: the later value wins and the first is lost | one key |
| `W008` | `form.submit()` in a script: it skips the `submit` event | `form.requestSubmit()` |
| `W009` | `{{ }}` inside an `onclick="..."`-style attribute: HTML escaping does not protect JavaScript | a fixed text, or a `data-` attribute |

---

## Built-In Language Server (`ob lsp`)

Orbita includes a native **LSP (Language Server Protocol)** server over stdio (`ob lsp`) providing:
- Real-time syntax & type diagnostics as you type.
- Hover documentation for `ob:*` standard library modules and local functions.
- Autocompletion for `require("ob:...")`, `@src/` aliases, and project symbols.
- Go-to-definition across modules.

### VS Code, Cursor & Antigravity Extension
Install the official **Orbita Language Extension** (`orbita-lang`), which automatically:
1. Launches `ob lsp` in the background whenever you open a `.tyl` or `.luax` file.
2. Highlights **TypeLua (`.tyl`)**, **LuaX (`.luax`)**, and **Orbita HTML templates (`.html`)** including `@if`, `@for`, `@empty`, `{{ }}`, `{{{ }}}`, `:attr`, and `@event`.

### Neovim (`nvim-lspconfig`)
Point Neovim directly to `ob lsp`:

```lua
-- init.lua
vim.api.nvim_create_autocmd("FileType", {
    pattern = { "typelua", "luax" },
    callback = function()
        vim.lsp.start({
            name = "orbita-lsp",
            cmd  = { "ob", "lsp" },
            root_dir = vim.fs.root(0, { "ob.toml", ".git" }),
        })
    end,
})
```

---

## CI Quality Gate Example

Combine `ob fmt --check`, `ob lint`, and `ob test` into a single fast CI check:

```bash
ob fmt --check && ob lint && ob test
```
