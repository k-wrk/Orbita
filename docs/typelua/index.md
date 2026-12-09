# Introduction to TypeLua (`.tyl`)

## Welcome to TypeLua

**TypeLua (`.tyl`)** is the typed scripting language at the heart of **Orbita**. It combines the legendary simplicity, small footprint, and native JIT performance of Lua with **gradual static type annotations**, modern ergonomics (string interpolation, compound assignments, `continue`, `if`-expressions), and built-in **module path aliases** (`@src/`).

If you have ever written **TypeScript**, **Python**, **Ruby**, or **PHP**, you will feel at home in TypeLua within 15 minutes. There is no complex build pipeline, no `node_modules`, and no 50-page language spec to memorize — just clean, expressive code that runs natively inside Orbita's Rust runtime.

---

## Why TypeLua?

Most web and CLI ecosystems force an uncomfortable trade-off:
- **Dynamic scripting languages** (Python, Ruby, PHP, JavaScript) are fast to write, but lack a single-binary runtime, eat hundreds of megabytes of RAM, or require heavy build toolchains to add types.
- **Systems languages** (Rust, Go, C++) compile to tiny fast binaries, but slow down day-to-day product iteration for business logic, templates, and rapid prototyping.

**Orbita bridges both worlds:**
- **Rust handles the heavy lifting** — HTTP/2 networking (Hyper/Tokio), SQLite/PostgreSQL/MySQL connection pools, Argon2id cryptography, template compilation, caching, and file watching.
- **TypeLua handles your application logic** — routes, services, models, policies, background jobs, CLI commands, and even reactive browser Islands — executing at near-native speed on a JIT-compiled VM with **gradual static types** checked right in your editor via `ob lsp`.

---

## Your First TypeLua Script

Create a file named `hello.tyl`:

```lua
-- hello.tyl
local function greet(name: string, excited: boolean?): string
    local suffix = if excited then "!" else "."
    return `Hello, {name}{suffix}`
end

print(greet("Orbita", true))
print(greet("World"))
```

Run it directly with `ob run`:

```bash
ob run hello.tyl
```

Output:

```text
Hello, Orbita!
Hello, World.
```

Notice four things immediately:
1. **Type annotations are optional and gradual**: `name: string`, `excited: boolean?`, and return type `: string`.
2. **Backtick string interpolation**: `` `Hello, {name}{suffix}` `` evaluates expressions cleanly without noisy `..` concatenation.
3. **Inline `if ... then ... else` expressions**: no awkward ternary hacks.
4. **Zero compilation step**: Orbita strips/checks types and JIT-compiles `.tyl` in milliseconds.

---

## Interactive Exploration with `ob repl` & `ob eval`

Just like Elixir's `iex` or Python's REPL, Orbita ships with an interactive shell so you can experiment with every example in this guide:

```bash
# Start an interactive TypeLua REPL
ob repl

# Or evaluate a one-liner directly
ob eval 'local x: number = 21; print(`Answer: {x * 2}`)'
```

Inside a fullstack project, you can also launch `ob console` (alias `ob tinker`), which boots your REPL with access to your project's `config.toml`, `ob:db`, and `@src/` modules.

---

## Coming from TypeScript, Python, or PHP?

Here are the **five differences** that trip up newcomers in their first hour — learn these once and TypeLua becomes effortless:

| Concept | JS / Python / PHP | TypeLua (`.tyl`) |
| :--- | :--- | :--- |
| **Inequality** | `!=` | `~=` (not `!=`!) |
| **Array indexing** | 0-based (`arr[0]`) | **1-based** (`arr[1]`) |
| **Truthiness** | `0`, `""`, `[]` are falsy | **Only `false` and `nil` are falsy** (`0` and `""` are truthy!) |
| **String concat** | `+` or `.` | `..` or backtick `` `{a}{b}` `` |
| **Variables** | `let` / `const` | Always use **`local`** (omitting `local` creates a global!) |

!!! warning "Always Declare Variables with `local`"
    In Lua/TypeLua, writing `x = 10` without `local` creates a **global variable** shared across the VM. Always prefix variable and helper function declarations with `local` (`local x = 10`, `local function helper() ... end`).

---

## Guide Roadmap

Read these chapters in order like a short book — each one builds cleanly on the last:

1. **[Basic Types & Operators](basic-types.md)** — Numbers, strings, interpolation, booleans, `nil`, arithmetic, and comparison rules.
2. **[Tables & Lists](tables-and-lists.md)** — Arrays, dictionaries, `ipairs`/`pairs`, cloning, and functional patterns.
3. **[Control Flow](control-flow.md)** — `if/elseif/else`, inline `if`-expressions, `for`, `while`, `repeat`, and `continue`.
4. **[Functions & Modules](functions-and-modules.md)** — Closures, multiple return values, `require()`, and `@src/` path aliases.
5. **[Type System](type-system.md)** — `type` aliases, optional types (`T?`), unions, intersections, generics, and type narrowing.
6. **[Classes & OOP (`ob.class`)](classes.md)** — Constructors, methods, inheritance, and when to prefer plain modules vs. classes.
7. **[Error Handling](error-handling.md)** — `(result, err)` tuples, `pcall`, `xpcall`, `assert`, and Orbita's Rust/Ignition diagnostics.

---

**Next:** [Basic Types & Operators →](basic-types.md)
