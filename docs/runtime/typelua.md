# VM & Architecture (Under the Hood)

> Looking to learn the language? Start with the **[TypeLua Language Guide](../typelua/index.md)** (Basic Types, Tables, Control Flow, Type System, Classes & Error Handling).

## Execution Engine

Orbita embeds a JIT-compiled Lua VM (powered under the hood by **Luau JIT**) inside a single Rust/Tokio binary:

- **Native gradual typing:** executes `.tyl` and `.lua` directly with zero separate transpilation step.
- **High performance:** native JIT compilation + incremental garbage collection + multi-core worker support.
- **Sandboxed by design:** unsafe raw OS/FFI globals are omitted by default — all filesystem, network, subprocess, and environment access flows through Orbita's permission-checked Rust standard library (`ob:*`).

## Shebang Support

Any `.tyl` or `.lua` script can start with `#!/usr/bin/env ob` — Orbita strips the shebang line automatically before execution.
