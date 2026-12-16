# AI Agents & Machine-Readable Docs

## Introduction

**Orbita** is designed from the ground up to be **AI-agent friendly** — whether you work with Antigravity, Claude Code, Cursor, GitHub Copilot, or custom autonomous workflows. Instead of letting AI agents guess outdated Lua patterns or hallucinate React hooks, Orbita gives agents direct, authoritative, zero-latency access to exact framework APIs right from the CLI and the docs site.

---

## 1. `AGENTS.md` in Every New Project (`--agent`, `--no-agent`)

A new project gets a project-ready **`AGENTS.md`** by default:

```bash
ob init --web my-app          # writes AGENTS.md too
ob init --api my-api --no-agent   # opt out

# Add it to a project that already exists (writes only AGENTS.md)
ob init --agent
```

`--agent-init` is the old name of `--agent`: it still works and prints a deprecation notice.

`AGENTS.md` teaches AI coding assistants your project's exact conventions:
- `.tyl` + `.html` paired views (never React/JSX for server views) and `reactive()` / `signal()` for browser Islands.
- `ob:db` fluent Query Builder & multi-driver SQLite/Postgres/MySQL patterns.
- `ob:config` Spring Boot-style TOML profiles (`config.toml`, `config.local.toml`) and `[permissions]` in `ob.toml`.
- `@src/` and `[paths]` aliases, `ob g` generators, `ob db migrate`, and `ob test`.

### Keep agents away from data and secrets

```bash
ob agent ignore
```

writes `.geminiignore` and `.aiderignore` (the file names come from each tool's own documentation; a file that
exists is never changed) with one list: `storage/`, `*.db`, `.env*`, `config.local.toml`, `.ob/`, `dist/`, `target/`,
logs and backups. It also prints, as text for you to paste, the `permissions.deny` rules for Claude Code's
`.claude/settings.json` and the paths for GitHub Copilot's content exclusion (a repository setting, not a file).
Cursor, Windsurf and Antigravity are not covered: their ignore files could not be confirmed from official
documentation. These are requests to the tool, not a sandbox: a shell command can still read a file.

### Keep the skills in step with `ob`

The skills in `.agents/skills/` are yours to edit, and each records the Orbita version that wrote it
(`orbita-version:`). After `ob upgrade`:

```bash
ob agent skills            # shows which skills differ and how (- yours, + this ob's); changes nothing
ob agent skills --update   # asks, then replaces them; your copy is kept as SKILL.md.bak
```

---

## 2. Offline CLI Documentation (`ob docs` & `ob search`)

AI agents and developers can query Orbita's built-in documentation **offline**, straight from the terminal, without burning browser fetches or hitting rate limits:

```bash
# List all available documentation topics
ob docs

# Read a specific topic directly in the terminal (prints the full guide)
ob docs db
ob docs auth
ob docs cache
ob docs router
ob docs cli
ob docs templates

# Every guide is bundled: open one by path or by unique file name
ob docs stdlib/storage
ob docs testing-guide

# Full-text search across every bundled guide
ob search "transaction"
ob search "jwt_sign"
ob search "reactive"
```

---

## 2b. Skills in your project

`ob init --web` and `--api` also write five domain skills to `.agents/skills/`
(`writing-orbita-apps`, `writing-orbita-db`, `building-orbita-ui`, `testing-orbita`, `deploying-orbita`) that point the
agent at the right commands and guides. See [Project Kit & Agent Skills](project-kit.md).

---

## 3. Machine-Readable `llms.txt`

Orbita publishes an official **`llms.txt`** index at:

```text
https://k-wrk.github.io/Orbita/llms.txt
```

Point any LLM or agentic IDE to `llms.txt` to load a structured map of Orbita's TypeLua guide, `ob:*` standard library, security model, deployment guides, and cookbook recipes in a single request.
