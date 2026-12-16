# Decisions: Orbita and AI agents

Orbita is used more and more by coding agents. These nine decisions say how the framework treats them. Each has a
status: **in** (shipped), **partly** (some of it shipped) or **planned**.

## 1. The first reader of the docs is the agent. *(principle)*

Guides are short, exact and runnable, with one canonical way to do each task. The site's prose derives from the
guides, not the other way round. No rewrite is planned; new guides follow the rule.

## 2. One obvious way. *(partly)*

Where two idioms exist, the framework picks one and `ob lint` warns on the other. The first rules are `W004` to
`W008` (see [Editor & quality](../tooling/editor-and-quality.md)); which idiom wins is decided area by area when each
rule is written.

## 3. Feedback loops. *(in)*

The verification commands print JSON: `ob doctor`, `ob routes`, `ob test`, `ob lint` and `ob db status` take
`--json`. Page checks (`ob check pages`) and screenshot diffs are not planned before 1.0.

## 4. Guard rails. *(in)*

A command that changes data prints what will change and asks; without a terminal and without `CI` set it needs
`--yes`. This covers `ob db migrate`, `rollback`, `prepare`, `seed` and `ob resource apply`. See the
[database guide](../stdlib/db.md).

## 5. Generators in the centre. *(partly)*

An agent should use `ob g` and `ob resource apply` before writing files by hand. The generated `AGENTS.md` says so;
the skills are being brought in line.

## 6. Project memory. *(planned)*

Skills carry the framework version; `ob upgrade` will show a diff of the project's skills against the new ones and
ask before replacing them. `ob` never writes `docs/decisions.md` of a project by itself.

## 7. Safety. *(planned)*

An agent mode **with** an audit log, before 1.0: narrower defaults, one JSON line per command in
`storage/logs/agent.log`. The design needs the owner's approval before code. Meanwhile the line on what an agent
never does unasked is in `AGENTS.md`: push, publish, delete data.

## 8. Measuring. *(planned, after 1.0)*

A public agent benchmark belongs in `orbita-bench`, once it exists.

## 9. What stays human. *(in)*

`ob test` and `ob lint` end with what was and was not verified, in text and in the `summary` of `--json`, and
`AGENTS.md` asks the agent to relay it. There is no new command.
