# Developer Experience (DX)

## Introduction

Fast feedback loops make building software joyful. **Orbita** ships with a complete suite of integrated developer tools — inspired by **Laravel Artisan/Ignition**, **Rails Console**, and **Rust `rustc`** — so you spend your time building features instead of fighting tooling.

---

## Live Reload & Auto-Compilation (`ob run --watch`)

Start your development server with `--watch`:

```bash
ob run dev
# equivalent to: ob run --watch src/main.tyl
```

Whenever you save a `.tyl`, `.html`, `.css`, or `.luax` file:
1. **Reactive Islands** in `src/**/islands/*.luax` are automatically recompiled to `public/islands/*.js`.
2. **Layer 1 `.html` template caches** are invalidated immediately.
3. **The TypeLua server restarts cleanly** in milliseconds and notifies open browser tabs via `/__orbita/reload` to refresh automatically.

### The development panel

On a terminal, `ob run dev` opens a panel instead of scrolling the shell: a tab per process on the left (`server`,
`worker` when the project has a `[queue]`, and `watch` for the file-watch lines), the output of the selected one on
the right, and the keys at the bottom.

| Key | Does |
| :--- | :--- |
| `←` `→`, `Tab`, `1`-`3` | Switch tab |
| `↑` `↓`, `PgUp` `PgDn`, `Home` | Scroll the history (10,000 lines per tab) |
| `End` | Follow new output again |
| `q`, `Ctrl+C` | Quit: stops the processes, leaves the terminal clean (nothing is left in the scrollback) |

A mark next to each tab shows its state: `●` running, `○` ended, `✗` failed, `■` stopped. If the `server` ends the
others are stopped and marked `■`; the panel stays open so you can read why, until you quit. If the worker ends
the server keeps running.

`ob run dev --no-tui` prints the output as before (it is also what you get when the output is not a terminal, or with
`ORBITA_NO_TUI=1`). The panel is a build feature, `tui`, on by default.

---

## Interactive Error Debugger & Rust-Style CLI Diagnostics

When something goes wrong in development (`APP_ENV != "production"`), Orbita gives you immediate clarity in **both** the terminal and the browser:

### Terminal (Rust `rustc`-Style)
Uncaught errors in `ob run`, `ob test`, `ob cmd`, or HTTP handlers print a colored diagnostic with the exact file, line number, surrounding code snippet, red `^^^` carets, and clean application stack trace:

```text
error[DatabaseError]: ob:db invalid SQL identifier 'bad..col'
  --> src/apps/issues/routes/issues/[id].tyl:12
   |
11 |     :left_join("users", "issues.author_id", "users.id")
12 |     :where("bad..col", "=", id)
   |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^ ob:db invalid SQL identifier 'bad..col'
13 |     :first()
   |
  stack trace:
     1. src/apps/issues/routes/issues/[id].tyl:12 in ?
     2. src/apps/issues/routes/issues/[id].tyl:8  in function 'load'
```

### Browser (Laravel Ignition–Style 500 Debugger)
In development mode, unhandled HTTP 500 errors render the interactive **Orbita Error Debugger**:
- Clickable **Stack Frames** distinguishing `APP` frames from `RUNTIME` frames.
- Dark code editor showing **±6 lines** around the failing line with inline error callout.
- **Request Context** table (`Method`, `Path`, `Query String`, `Route Params`).
- For API callers sending `Accept: application/json`, returns clean structured JSON (`status`, `kind`, `error`, `file`, `line`).
- In `APP_ENV=production`, all internal details are hidden automatically.

---

## Built-In Dev Profiler (`/__orbita/debug`)

While running in development mode, open **`http://127.0.0.1:3000/__orbita/debug`** in your browser to inspect:
- Every registered HTTP route (method + pattern).
- Active database driver (`sqlite` / `postgres` / `mysql`) and cache driver (`memory` / `sqlite` / `redis`).
- Layer 1 compiled template cache count and Layer 2 asset ETag cache count.

*(Automatically disabled when `APP_ENV=production`.)*

---

## Interactive Console (`ob console` / `ob tinker`)

Just like `php artisan tinker` or `rails console`, launch an interactive REPL wired into your project's `config.toml`, `ob:db`, and `@src/` modules:

```bash
ob console
```

```lua
> local Users = require("@auth/model")
> print(Users:count())
4
> local u = Users:find(1)
> print(u.email)
admin@orbita.dev
```

---

## Code Generators (`ob g`)

Scaffold consistent feature modules, routes, components, models, resources, auth, migrations,
locales, and custom CLI commands in seconds:

```bash
ob g app billing                        # creates src/apps/billing/{model,service,routes/}
ob g route billing/invoices             # creates paired invoices.tyl + invoices.html
ob g component billing/badge            # creates badge.{tyl,html,css}
ob g model Invoice number:string:unique # creates model, SQL migration, and test
ob g resource invoice total:integer     # creates resources/invoice.toml + CRUD + test
ob g auth                               # full session/JWT auth + login/register + middleware
ob g command sync_invoices              # creates src/commands/sync_invoices.tyl (`ob cmd sync_invoices`)
ob g migration create_invoices          # creates migrations/NNN_create_invoices.sql (Up/Down)
ob g locale pt-BR                       # publishes locales/pt-BR.toml for ob:i18n
```

See the full **[Code Generators (`ob g`)](../tooling/generators.md)** reference for every subcommand,
field modifier, and generated file layout.

---

## Standalone Tailwind CSS v4 (`ob tailwind`)

Use Tailwind CSS v4 with **zero Node.js or `npm`**:

```bash
ob tailwind -i src/styles/input.css -o public/styles.css --watch
```

Orbita automatically downloads and caches the official standalone Tailwind CSS binary for your OS/CPU on first run.
