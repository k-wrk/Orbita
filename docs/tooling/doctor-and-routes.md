# Project Health & Routing Table (`ob doctor`, `ob routes`)

## `ob doctor`

One command that answers *"is my environment sane?"*. Run it after cloning a project, after an
upgrade, and as a deploy gate.

```bash
ob doctor            # human-readable report
ob doctor --json     # machine-readable, for CI
ob doctor --strict   # warnings also fail the command
```

```text
[ok  ] ob.toml       valid, 2 dependencies
[ok  ] config        config.toml parses cleanly
[ok  ] config schema no unknown keys, types are valid
[ok  ] environment   APP_ENV = production
[FAIL] production secret  APP_SECRET is missing or shorter than 32 characters
[warn] migrations    1 pending (003_add_index.sql); run `ob db migrate`
[ok  ] port          127.0.0.1:3000 is free

7 check(s): 1 failed, 1 warning(s).
```

Exit status is `1` when any check fails (and, with `--strict`, when any check warns), so
`ob doctor --strict` works as a pre-deploy step.

| Check | What it looks at | Fails when |
| :--- | :--- | :--- |
| `ob.toml` | The manifest and its dependency specs | missing or invalid |
| `config` | Every `config*.toml` is parsed directly (the runtime silently ignores a broken file) | a file does not parse |
| `entry point` | `src/main.tyl`, `src/main.lua`, `src/server.tyl` | (warns if none) |
| `production secret`, `url`, `mail`, `database` | Only when `APP_ENV=production` | `APP_SECRET` shorter than 32 characters, when a source loads `ob:auth` (otherwise "not applicable"); warns for `http://` URL, `log` mailer, SQLite |
| `database` | SQLite path, or a TCP connection to PostgreSQL / MySQL | the server is unreachable |
| `cache`, `mongodb` | Redis / MongoDB reachability, only when configured | the server is unreachable |
| `queue` | `[queue]`: Redis or RabbitMQ reachability, AWS credentials for SQS, a registered custom driver (the `database` driver is covered by `database`) | the broker is unreachable or a setting is missing (warns when SQS/RabbitMQ have no `store`) |
| `migrations` | Pending migrations (needs a reachable database) | (warns) |
| `dependencies` | `ob.toml` vs `ob.lock` vs `.ob/packages/` | (warns: run `ob sync`) |
| `port` | `server.host:server.port` can be bound | (warns: already in use) |
| `secrets` | `.env`, `config.local.toml`, `storage/.app_secret` are git-ignored | (warns) |

Notes:

- Credentials in database URLs are never printed.
- The `migrations` check opens the database the same way `ob db status` does, which creates the
  migrations bookkeeping table if it does not exist yet. No other check writes anything.
- Reachability is a TCP connect with a 2 second timeout; it does not authenticate.

## `ob routes`

Prints the routing table without starting the server.

```bash
ob routes                  # runs src/main.tyl (or main.lua / server.tyl)
ob routes src/api.tyl      # a specific entry file
ob routes --json           # for CI or tooling
```

```text
METHOD  PATH               KIND     SOURCE
GET     /api/v1/items/:id  handler  -
POST    /api/v1/items      handler  -
ANY     /                  file     src/apps/home/routes/index.tyl
GET     /public/*          static   public
```

| Column | Meaning |
| :--- | :--- |
| `METHOD` | `GET`, `POST`, ... or `ANY` for file routes that answer every method |
| `PATH` | The pattern, with `:param` and `*catchall` segments |
| `KIND` | `handler` (a Lua function registered with `app:get(...)`), `file` (a file-based route) or `static` (a static directory) |
| `SOURCE` | The route file or directory; `-` for function handlers |

Rows appear in match order, most specific first.

> **The entry point runs.** `ob routes` evaluates your entry file so the routes get registered:
> top-level code (opening the database, creating tables, reading config) executes exactly as under
> `ob run`. Only `http.serve` is skipped, so nothing listens on a port.

## Colors

`ob` colors its output (errors, `ob test`, `ob doctor`, `ob tasks`, `ob queue`, `ob db`, `ob resource`)
only when the stream is a terminal, so a pipe or a redirected file gets plain text.

| Variable | Effect |
| :--- | :--- |
| `NO_COLOR` (any non-empty value) | No colors, whatever else is set |
| `CLICOLOR_FORCE=1` or `FORCE_COLOR=1` | Colors even when piped (a CI log that renders ANSI) |
| `CLICOLOR=0` or `TERM=dumb` | No colors on a terminal |
| `--color auto|always|never` (any command) | Wins over all of the above, `NO_COLOR` included |

From 0.9.25 every command is painted the same way, not only `ob test` and `ob doctor`:

- **Green** for what worked or was created (`+ file`), **yellow** for a warning or a change (`~ file`), **red** for an
  error, **cyan** for paths and commands, **dim** for what is secondary, **bold** for headings.
- `ob --help` and `ob <command> --help` have colored headings, flags and placeholders, and the main commands end with
  examples. A usage error shows the command it suggests in the same style.
- `ob routes` colors the method (`GET` green, `POST` yellow, `PUT`/`PATCH` blue, `DELETE` red); `ob lint` colors the file,
  line and rule; `ob db status`, `ob tree`, `ob self list`, `ob generate`, `ob init` and `ob resource apply` mark what was
  created, changed or kept; `ob install`, `ob upgrade` and `ob sync` show a spinner on a terminal while they download.
- `--json` is never painted, and a pipe or a redirected file never gets escape codes. `ob tree --json` and
  `ob self list --json` join the commands that have it.
- On Windows the console is switched to ANSI mode at start, so classic consoles show colors instead of `←[32m`.

The colors are the 16 standard ones, so they follow the theme of your terminal, light or dark.

### More in 0.9.25

- `ob config show` tells the TOML apart: sections in bold cyan, keys in cyan, strings green, numbers and booleans
  yellow, and masked secrets (`"***"`) in bold red. `--json` stays plain.
- `ob build` ends with one line: what it wrote, the size and how long it took.
- `ob queue failed` colors the queue, the tries and the error; the other `ob queue` and `ob db` messages follow the palette.
- `ob test` shows a failed `expect(...).to_equal(...)` as two lines, `expected:` in green and `received:` in red,
  with the tables written out.
- `ob run <script>` and `ob cmd <name>` suggest the closest name (`did you mean`) when it is a typo.

## Shell completions

`ob completions <bash|zsh|fish|powershell>` prints a script that completes subcommands (nested ones too, such as
`ob db migrate`) and flags. It is generated from the same definition as `--help`, so it never lags behind.

```bash
ob completions zsh > ~/.zfunc/_ob     # zsh: put ~/.zfunc in fpath, then run compinit
eval "$(ob completions bash)"         # bash: try it in this session; add the line to ~/.bashrc
ob completions fish | source          # fish: try it in this session
```

For zsh the script uses `bashcompinit`, so it completes words but does not show the one-line description of each.
