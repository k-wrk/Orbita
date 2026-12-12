# Architecture decisions

Short records of decisions that are costly to reverse. Add a new one when you choose a
database, an auth scheme, a hosting model, or anything a newcomer would otherwise have to ask
about. Never edit an accepted decision; write a new one that supersedes it.

Template:

```markdown
## ADR-NNNN: Title

- Status: proposed | accepted | superseded by ADR-NNNN
- Date: YYYY-MM-DD

### Context
What forces are at play?

### Decision
What we will do.

### Consequences
What becomes easier, what becomes harder.
```

---

## ADR-0001: Orbita, with SQLite locally and PostgreSQL when deployed

- Status: accepted
- Date: (the day you ran `ob init`)

### Context

The project needs a web backend that is quick to start and cheap to run, and a database that
works with zero setup on a laptop but scales past one machine.

### Decision

- The application is written in TypeLua and runs on Orbita (`ob`).
- Local development and the test suite use SQLite (`storage/app.db`): no services to install.
- Anything deployed beyond a single node uses PostgreSQL, selected by `DATABASE_URL`.
  `just up` starts one in Docker on port 5433 for parity checks.
- Schema changes are SQL migrations in `migrations/` (`ob g migration`, `ob g model`), never
  edited by hand in a running database.

### Consequences

- The `ob:db` DSL hides most dialect differences, but SQL written by hand in migrations or
  `db:query` must work on both SQLite and PostgreSQL, or be guarded per dialect.
- Run `just up` before a release to exercise the PostgreSQL path.
