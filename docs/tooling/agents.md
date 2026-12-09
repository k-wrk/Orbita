# AI Agents

Orbita is designed to work cleanly with AI coding agents (**Claude Code**, **Cursor**, **Codex**, **Antigravity**, and others) without API hallucinations — using three zero-setup tools inspired by modern agent-first frameworks.

---

## 1. Generate `AGENTS.md` (`ob init --agent-init`)

Opt-in to generating a tailored **`AGENTS.md`** in any new or existing Orbita project:

```bash
# Add AGENTS.md to an existing project
ob init --agent-init

# Or combine with any scaffold
ob init my-app --web --agent-init
ob init my-api --api --agent-init
ob init my-tool --cli --agent-init
```

`AGENTS.md` gives your coding agent the exact TypeLua rules (`~=` instead of `!=`, 1-indexed arrays, `@src/` path aliases), architecture conventions (`ob.toml` vs `config.toml`, paired `.tyl`+`.html` views, `reactive()` Islands), and verification commands (`ob test`, `ob fmt`, `ob lint`).

---

## 2. Offline Docs CLI (`ob docs` & `ob search`)

Instead of guessing `ob:*` APIs from outdated training data, agents can query the exact reference built right into your installed `ob` binary — **100% offline**:

```bash
# List all built-in reference topics
ob docs

# Read a specific topic
ob docs typelua
ob docs ob:router
ob docs ob:db
ob docs ob:cache
ob docs ob:auth
ob docs ob:cli
ob docs templates

# Search across every topic
ob search jwt
ob search rollback
ob search reactive
```

---

## 3. `llms.txt` for Web-Connected Agents

Orbita publishes a structured [`llms.txt`](https://k-wrk.github.io/Orbita/llms.txt) index following the [llmstxt.org](https://llmstxt.org) convention so web-enabled agents and IDEs can discover every guide and API reference cleanly:

```text
https://k-wrk.github.io/Orbita/llms.txt
```
