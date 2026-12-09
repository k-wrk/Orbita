# Single-File Binary & Asset Embedding (`ob build`)

## Introduction

One of Orbita's standout superpowers is compiling your entire application — TypeLua scripts, paired `.html` templates, compiled JavaScript Islands, CSS, images, and SQL migrations — into a **single, zero-dependency native executable**.

Copy that one file onto any Linux or macOS server (or into a minimal `debian:bookworm-slim` Docker image) and run it directly. No `ob` CLI installation, no Node.js, no Lua runtime, and no `node_modules` folder required on the target machine.

---

## Compiling a Standalone Executable (`--compile`)

```bash
ob build src/main.tyl --compile -o dist/my-app
```

When `--compile` runs, Orbita:
1. Automatically compiles any reactive Islands under `src/**/islands/*.luax` into `public/islands/*.js`.
2. Packs every script in `src/`, every installed package in `.ob/packages/`, and every file matching `[embed].include` in `ob.toml` (plus any `--embed` globs) into an in-memory bundle.
3. Embeds your resolved sandbox permissions (from `[permissions]` in `ob.toml` or CLI flags).
4. Appends the bundle cleanly to a self-contained copy of the native Orbita runtime at `dist/my-app`.

Run your compiled binary directly:

```bash
./dist/my-app
```

---

## Embedding Static Assets (`[embed]` & `--embed`)

Declare asset patterns once in `ob.toml`:

```toml
# ob.toml
[embed]
include = ["public/**", "migrations/**", "locales/**"]
```

Or pass additional patterns on the command line:

```bash
ob build src/main.tyl --compile \
  --embed 'public/**' \
  --embed 'migrations/**' \
  -o dist/my-app
```

Inside your app, `app:static("/public", "public")`, paired `.html` templates, and `ob:embed` (`embed.read("locales/pt-BR.json")`) all read seamlessly from the embedded bundle in memory when running as a compiled executable, and from disk during development (`ob run --watch`).

---

## Building Standalone CLI Tools (`--cli`)

`ob build --compile` isn't only for web servers — it's ideal for shipping internal DevOps or developer CLI tools (`ob init --cli`):

```bash
ob build src/main.tyl --compile -o dist/ops-cli
./dist/ops-cli --help
./dist/ops-cli deploy --env prod --dry-run
```

All command-line arguments passed to `./dist/ops-cli` are forwarded directly to `ob:cli`'s `app:run()`.

---

## Transpiling to Plain Lua or Browser JS (`--target`)

In addition to `--compile`, `ob build` supports two transpilation targets:

| Command | Output | Use Case |
| :--- | :--- | :--- |
| `ob build src/main.tyl --compile -o dist/app` | Standalone native binary | Production web apps, APIs, and CLI tools |
| `ob build src/app.tyl --target lua -o dist/app.lua` | Plain Lua 5.1/Luau | Embedding inside external Lua hosts |
| `ob build src/islands/notes.luax --target js -o public/islands/notes.js` | ES Module `.js` | Reactive browser Islands (`reactive()`, `signal()`) |
