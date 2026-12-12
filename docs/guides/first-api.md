# Your First API: from `ob init` to production

This is the whole path in one page: create an API, give it a model and a database, test it, and
run it as a single binary in production. Every command below was run as written. Allow about
twenty minutes.

You need the `ob` binary ([Installation](../getting-started/installation.md)). Nothing else:
the database is SQLite until you decide otherwise.

## 1. Create the project

```bash
mkdir shop && cd shop
ob init --api
```

```text
Initialized Orbita API project (20 file(s)):
  + ob.toml
  + config.toml
  + src/main.tyl
  + src/app.tyl
  + src/apps/items/routes.tyl
  ...
```

`ob init` works in the current folder. You get a JSON API with an `items` resource, tests, a
`justfile`, a `docker-compose.yml` for PostgreSQL, `DEPLOY.md` (the production checklist), and agent
skills. See [Project Kit](../tooling/project-kit.md) for each file.

## 2. Add a model

```bash
ob g model Note title:string:required body:string
```

```text
  + src/models/note.tyl
  + src/models/note_test.tyl
  + migrations/001_create_notes.sql
```

One command writes the model, its migration for the configured database, and a passing test.
Change the model later and let Orbita write the migration:
`ob db migrate --generate --name add_note_pinned` ([Database](../stdlib/db.md)).

## 3. Prepare the database

```bash
ob db prepare
```

```text
Migrations: applied 1.
Seed: no seed script (seeds/seed.tyl or database/seed.tyl).
Database is ready.
```

`ob db prepare` applies pending migrations and runs `seeds/seed.tyl` only the first time. It is
safe to run on every start, locally and in a deploy.

## 4. Run it and call it

```bash
ob run dev
```

```bash
curl -s -X POST http://127.0.0.1:3000/api/v1/items \
  -H 'content-type: application/json' -d '{"name":"Widget","price":9.5}'
```

```json
{"item":{"id":1,"price":9.5,"created_at":"2026-12-12 06:15:03","name":"Widget"}}
```

A request that fails validation answers with a [problem document](error-responses.md):

```bash
curl -s -X POST http://127.0.0.1:3000/api/v1/items \
  -H 'content-type: application/json' -d '{"name":"x"}'
```

```json
{"type":"https://k-wrk.github.io/Orbita/problems/#unprocessable-entity","title":"Unprocessable Entity",
 "status":422,"detail":"The request body is invalid","instance":"/api/v1/items",
 "code":"validation_failed","errors":{"name":"..."}}
```

> `ctx:validate` returns **only the fields that have a rule**. A field you store but never listed
> is silently dropped, so give every field a rule (`price = "number|min:0"`).

`ob routes` prints every route, and the app already answers `GET /_orbita/health` and
`GET /_orbita/ready` for probes.

## 5. Test it

```bash
ORBITA_DB=:memory: ob test
```

```text
src/apps/items/items_test.tyl
  [PASS] API /api/v1/items :: GET /api/health returns 200 ok
  ...
Summary: 5 passed, 0 failed
```

`ORBITA_DB=:memory:` keeps tests off your development database. More in [Testing](testing.md).

## 6. Protect a route

Issue a token and require it. The complete walk-through, with roles and policies, is
[Authentication](authentication.md).

## 7. Check the project

```bash
ob doctor
```

`ob doctor` checks the configuration (unknown keys and wrong types are errors), the secrets, the
database, migrations, the lockfile and whether the port is free. Run it before every deploy.

## 8. Build one binary

```bash
ob build src/main.tyl --compile -o dist/shop
```

The result is a single executable with your code and `migrations/` embedded. It needs no Lua, no
Node and no Rust on the server.

## 9. Run it in production

Production needs three things: the environment, a secret, and a database that survives restarts.

```bash
export APP_ENV=production
export APP_SECRET=$(openssl rand -hex 32)   # keep it; rotating it invalidates tokens and sessions
export PORT=3000
./dist/shop
```

```bash
curl -s http://127.0.0.1:3000/_orbita/ready
```

```json
{"status":"ready"}
```

In production a 500 never exposes its cause (the response has no `detail`; the log has it), and the
debug pages are off. Walk through `DEPLOY.md` once; it is the checklist.

To put it on a machine or a platform, pick the matching guide in [Deploying](deploying.md).

## Where next

| You want to | Read |
| :--- | :--- |
| Sign users in, roles and policies | [Authentication](authentication.md) |
| Cover more than the happy path | [Testing](testing.md) |
| Put it on a server or a platform | [Deploying](deploying.md) |
| Backups, logs, metrics, scaling | [Production Operations](production-operations.md) |
| Look something up | [`ob docs`](../tooling/agents.md) and the reference under *Standard Library* |
