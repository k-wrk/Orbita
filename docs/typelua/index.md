# Introduction to TypeLua (`.tyl`)

**TypeLua (`.tyl`)** is Orbita's modern, gradually typed dialect of **Lua**. It preserves Lua's legendary simplicity and small footprint while adding optional static type annotations, expressive inline conditionals, and native classes (`ob.class`) — with **zero separate build step**.

---

## Why TypeLua?

- **100% Lua-compatible:** standard `.lua` files and `.tyl` files interoperate seamlessly through `require()`.
- **Gradual typing:** start with plain Lua when prototyping, and add types (`string`, `number`, `User`, `"low" | "high"`) wherever you want clarity and editor autocomplete.
- **Instant execution:** run `.tyl` files directly with `ob run app.tyl` — no transpiler config, no `tsconfig.json`, no `node_modules`.
- **Sandboxed & fast:** powered under the hood by a JIT-compiled VM with native Rust standard libraries (`ob:*`) and Deno-style permissions (`--allow-*`).

---

## Your First TypeLua Script

Create `hello.tyl`:

```lua
type Greeting = {
    name: string,
    excited: boolean?,
}

local function greet(opts: Greeting): string
    local suffix = if opts.excited then "!" else "."
    return "Hello, " .. opts.name .. suffix
end

print(greet({ name = "Orbita", excited = true }))
```

Run it directly:

```bash
ob run hello.tyl
# Hello, Orbita!
```

Or try snippets interactively with `ob repl` (or `ob console` inside a project).

---

## Supported File Extensions

| Extension | Role |
| :--- | :--- |
| `.tyl` | **TypeLua** — Orbita's recommended language for backend apps, APIs, models, routes, and CLIs. |
| `.lua` | Standard Lua — executes natively alongside `.tyl` files. |
| `.html` | Orbita **HTML Templates** (`@if`, `@for`, `{{ expr }}`, `:attr`) paired with `.tyl` routes and components. |
| `.luax` / `.tylx` | Optional JSX-in-Lua syntax, primarily used for small reactive browser **Islands** compiled with `ob build --target js`. |

---

**Next:** [Basic Types & Operators →](basic-types.md)
