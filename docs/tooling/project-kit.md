# Project Kit & Agent Skills

`ob init --web` and `ob init --api` generate more than source files. A new project starts with the
tasks, local services, documentation and agent guidance a team would otherwise write on day one.

```text
justfile                   tasks: dev, up, doctor, test, check, migrate, worker, build, services, down
src/jobs.tyl               job definitions, required by the web server and the worker
src/worker.tyl             the queue worker: `ob worker` (or `just worker`)
docker-compose.yml         PostgreSQL, plus optional Redis and MongoDB (development only)
infra/dev.sh               starts PostgreSQL, migrates, runs the app with the dev profile
config.dev.toml            the `dev` profile (APP_ENV=dev)
README.md                  run locally, tests, configuration table, structure
docs/decisions.md          architecture decision records, with the first one filled in
.agents/skills/            four skills for AI coding agents
```

Existing files are never overwritten, so running `ob init --web` again in an older project only
adds what is missing.

## Tasks (`just`)

Install [`just`](https://github.com/casey/just) and run `just` to list the recipes.

| Recipe | Does |
| :--- | :--- |
| `just dev` | App with live reload on SQLite. No Docker needed. |
| `just up` | PostgreSQL in Docker, `ob db migrate`, then the app with the `dev` profile. |
| `just doctor` | `ob doctor`: config, secrets, database, migrations, lockfile. |
| `just test` | `ob test`. |
| `just check` | `ob fmt --check` and `ob lint`. |
| `just migrate` | `ob db migrate`. |
| `just worker` | `ob worker`: runs the jobs of `src/jobs.tyl` (see [Background jobs](../guides/background-jobs.md)). |
| `just build` | Single-file executable in `dist/`. |
| `just services` | Also start Redis and MongoDB. |
| `just down` | Stop the development services (volumes are kept). |

Every recipe is a thin wrapper over an `ob` command; the scripts in `ob.toml` still work without
`just`.

## Local services

`docker-compose.yml` publishes ports shifted from the defaults so it never collides with services
already installed on your machine:

| Service | Host port | Started by |
| :--- | :--- | :--- |
| PostgreSQL 16 | `5433` | `just up` |
| Redis 7 | `6380` | `just services` (profile `redis`) |
| MongoDB 7 | `27018` | `just services` (profile `mongo`) |

The credentials in the file are for local development only. Point the app at them with
`DATABASE_URL=postgres://orbita:orbita@127.0.0.1:5433/<db>`, `REDIS_URL=redis://127.0.0.1:6380` or
`MONGODB_URL=mongodb://127.0.0.1:27018/<db>`. The `--web` scaffold's `[permissions].net` already
allows these ports; add them in older projects.

## Architecture decisions

`docs/decisions.md` holds short records of choices that are costly to reverse, starting with
*ADR-0001: Orbita, with SQLite locally and PostgreSQL when deployed*. Add one whenever you pick a
database, an auth scheme or a hosting model. Never edit an accepted decision; write a new one that
supersedes it.

## Agent skills

`.agents/skills/<name>/SKILL.md` follows the format Claude Code, Cursor and similar agents load
automatically. Each skill is short and tells the agent which `ob` commands to run and which guide to
read (`ob docs <topic>`) instead of guessing an API.

| Skill | Use when |
| :--- | :--- |
| `writing-orbita-apps` | Adding routes, middleware, validation or templates. |
| `writing-orbita-db` | Defining models, queries or migrations, for SQL (`ob:db`) and documents (`ob:mongo`). |
| `building-orbita-ui` | Pages, forms, live blocks, assets, icons, uploads and checking a page in a browser. |
| `testing-orbita` | Writing or running `*_test.tyl` tests. |
| `deploying-orbita` | Preparing for production: secrets, build, Docker, health checks. |

Edit them freely; they belong to your project. See [AI Agents](agents.md) for `ob docs`,
`ob search` and `llms.txt`.

## Generators that fit the kit

```bash
ob g model Post title:string:required views:integer   # model + migration + test
ob g resource post title:string:required              # model + CRUD routes + migration + test, from resources/post.toml
ob db migrate --generate                              # migration from model changes
```

See [Database](../stdlib/db.md) for both.
