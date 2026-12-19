# Agent mode and the audit log

An AI agent that can run `ob` gets every permission the project gives `ob`, and nothing records what it ran.
Agent mode narrows what a command may do by default and keeps one log line for each command. It is off
until you turn it on, and outside it nothing changes.

## Turn it on

Either of these:

- set `ORBITA_AGENT=1` in the environment the agent runs in;
- add this to `ob.toml`, which switches it on for everyone who works in the project:

```toml
[agent]
mode = true
```

`ob init` never writes this by itself.

## What it narrows

In agent mode a command takes its permissions from `[permissions]` in `ob.toml` and from nothing else:

| Without the mode | In agent mode |
| :--- | :--- |
| `-A`, `--allow-all` and every `--allow-*` flag work | They are refused, with a message that names `[permissions]` |
| `allow_all = true` in `[permissions]` opens everything | It is ignored; the lists decide |
| `net` absent: the hosts of `config.toml` are allowed | `net` absent: no network at all |
| `write` may name any folder | `write` keeps only folders inside the project; `*` means the project folder |

Each limit opens with an entry in `[permissions]`, for example:

```toml
[permissions]
read  = ["."]
write = ["storage", "public"]
net   = ["127.0.0.1", "api.example.com"]
```

A command that needs a permission the mode withholds stops and says which key to add:

```text
permission denied: network access to 'api.example.com'. Agent mode takes permissions from ob.toml only: add `net = ["api.example.com"]` to [permissions] in ob.toml
```

Reading `.env` still depends on `env` in `[permissions]`, as before.

## The audit log

Each `ob` command run in agent mode appends one JSON line to `storage/logs/agent.log` (already ignored by git):

```json
{"time":"2026-12-17T10:15:02Z","command":"ob db migrate --yes","exit":0,"duration_ms":412}
```

- It holds the time (UTC), the command line, the exit code and the duration. It never holds the output of the
  command or any environment variable.
- The command line has no secrets: the value of a flag (`--token=...` or `--token ...`), the value of a
  `NAME=value` word and the password of a URL (`postgres://user:***@host/db`) are masked. Flags that take no
  value, such as `--yes` and `--json`, stay readable.
- `ob` only appends to the file; it does not rotate it. Delete it by hand when you want to start again. There is
  no switch in `ob` that turns the log off while the mode is on.
- A project folder is one with an `ob.toml`: a command run elsewhere is not logged.

Read it with `ob agent log` (newest first) or `ob agent log --json`:

```bash
ob agent log
ob agent log --json
```

The JSON document is `{ "ok": true, "items": [ { "time", "command", "exit", "duration_ms" } ] }`.

## What it does not stop

The log records; it does not protect. A process that can write the file can delete it. Agent mode covers what
goes through `ob`: an agent that can run a shell can still run `curl`, read any file the operating system lets
it read, or delete the log. It is not a sandbox. For a real limit use the sandbox and the permission settings of
the agent itself (`ob agent ignore` prints the ones for Claude Code and Copilot).

## What an agent never does unasked

The `AGENTS.md` that `ob init` writes tells an agent to commit locally, and never to push, publish, deploy or
delete data unless you asked for that exact action. See [Decisions: AI agents](agent-decisions.md).
