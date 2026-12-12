# Fuzzing

`cargo-fuzz` targets for the parsers that take untrusted input. They call `orbita::fuzzing`,
each entry point asserts an invariant and must never panic or hang.

| Target | What it checks |
|---|---|
| `template` | `.html` template compiler terminates and never panics |
| `multipart` | multipart parser: no panic, no part larger than the body |
| `mongo_filter` | a filter with a server-side JS operator key (`$where`, …) is never accepted |
| `sql_ident` | accepted SQL identifiers contain only `[A-Za-z0-9_]` |
| `url_decode` | percent-decoding never panics |
| `pg_placeholders` | `?` → `$n` rewriting never panics and never loses text |
| `luax` | TypeLua → Lua and → JS compilers never panic |
| `format_lua` | the formatter never panics |

```bash
rustup toolchain install nightly --profile minimal
cargo install cargo-fuzz --locked
cd fuzz
cargo +nightly fuzz run template -- -max_total_time=60 -timeout=10
```

`corpus/<target>/seed*` are hand-written starting points; `regress*` are inputs that once
crashed or hung the code (fixed; keep them). A crash is written to `artifacts/<target>/`:
reproduce it with `cargo +nightly fuzz run <target> artifacts/<target>/<file>`, fix it, add a
unit test next to the code, then copy the file to `corpus/<target>/regress-<name>`.

Findings so far: `js_compiler` sliced a `&str` at a non-character boundary (panic on non-ASCII
input), and the template compiler looped forever on a stray `/` inside an open HTML or
component tag (both fixed, with unit tests).
