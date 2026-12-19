# Compile to JavaScript (`--target js`) & Reactive Islands

Inspired by **Gleam** and **Vue/Solid**, Orbita includes a compiler from **Lua / TypeLua (`.tyl`) / `.luax` to modern JavaScript (ES Modules)** with a tiny built-in reactive runtime (`reactive`, `signal`, `computed`, `hydrateIslands`) — letting you build granular interactive **Islands** with zero Node.js bundler.

## Usage

```bash
ob build src/islands/counter.luax --target js -o public/islands/counter.js
```

## Reactive Primitives (No `useState` Required)

Every compiled ES Module shares a single global reactive runtime (`globalThis.__ob_rt`), so multiple Islands on the same page can be hydrated in one `hydrateIslands({ ... })` call and share state effortlessly.

### 1. `reactive(obj)` — Local State & Shared Stores (Vue / Pinia Style)

Mutate properties directly — no `[val, setVal]` tuples or hook rules:

```lua
-- src/islands/pomodoro.luax
return function(props)
    local state = reactive({
        seconds = (props.focus_mins or 25) * 60,
        running = false,
    })

    local function reset()
        state.running = false
        state.seconds = 1500
    end

    return (
        <div class="card">
            <p>{tostring(state.seconds)}s</p>
            <button onClick={function() state.running = not state.running end}>
                {if state.running then "Pause" else "Start"}
            </button>
            <button onClick={reset}>Reset</button>
        </div>
    )
end
```

### 2. Shared Stores & `require("./...")` → ES `import`

When `reactive({...})` is called at module top-level, it becomes a **shared reactive store** across any number of granular Islands. Top-level `local x = require("./...")` compiles directly to ES `import x from "./....js"`:

```lua
-- src/islands/kanban_store.tyl
return reactive({
    prio = "all",
    cards = {},
})
```

```lua
-- src/islands/kanban_filter.luax
local store = require("./kanban_store")

return function()
    return (
        <div class="tabs">
            <button onClick={function() store.prio = "all" end}>All</button>
            <button onClick={function() store.prio = "high" end}>High</button>
        </div>
    )
end
```

### 3. `signal(initial)` & `computed(fn)` (Angular / Solid Style)

```lua
local count = signal(0)
local doubled = computed(function() return count() * 2 end)

count.set(count() + 1)
-- or count.update(function(v) return v + 1 end)
```

---

### 4. `ref`, `onMount`, `onCleanup` (lifecycle)

Call them inside the component, like `reactive` and `useState`:

```lua
return function(props)
    local box = ref()                       -- box.current is the element once drawn

    onMount(function()                      -- runs once, after the first draw
        local width = box.current.offsetWidth
        local timer = setInterval(tick, 1000)
        return function() clearInterval(timer) end   -- a returned function is a cleanup
    end)

    onCleanup(function() log("gone") end)  -- runs when the island is removed

    return <div ref={box}>...</div>
end
```

- `ref={box}` sets `box.current` to the element on every draw (a function also works: `ref={function(el) ... end}`).
- `mount(Component, container)` returns an `unmount()` function: it runs the cleanups (last registered first), empties the container and stops
  further draws. `hydrateIslands` keeps it on the element and calls it before mounting the same element again.
- A redraw **patches** the page instead of rebuilding it: only the text, attributes, styles and children that changed are touched, so focus, selection, scroll and CSS transitions survive, and a `ref` keeps pointing at the same element. Give list items a `key` (`<li key={item.id}>`) and they are moved, not rebuilt, when the list changes. `onMount` runs once.

---

## What Gets Compiled

- **TypeLua annotations:** strips type annotations (`local x: number = 1`, typed parameters/returns, `type Foo = { ... }`).
- **ES Imports & Exports:** top-level `local M = require("./mod")` → `import M from "./mod.js"`; top-level `return ...` → `export default ...`.
- **Multiline tables & JSX:** multiline `reactive({ ... })` tables and multiline `return (<div />)` blocks compile cleanly.
- **Functions as arguments:** `onMount(function() ... end)` may span several lines, and `return function() ... end` inside a function becomes an arrow function.
- **Functions on one line:** `local function inc() state.n = state.n + 1 end` compiles to its own JavaScript function; it no longer swallows the lines that follow.
- **Control flow:** `if / elseif / else / end`, inline Luau ternaries (`if c then a else b`), `while`, numeric `for`, and `ipairs`/`pairs`.
- **Operators & shims:** `..` → `+`, `~=` → `!==`, `==` → `===`, `and` → `&&`, `or` → `||`, `not` → `!`, `nil` → `null`, `#x` → `x.length`, plus built-in `tostring`, `tonumber`, `print`, and `math` (`floor`, `ceil`, `abs`, `min`, `max`, `round`, `random`).
- **`style` as a table:** `<div style={{ display = "none", ["--p"] = 40 }}>` sets each property on the element (custom properties and dashed names included); a string still works.
- **Built-in micro-runtime:** `ob_jsx`, `renderToString`, `escapeHtml`, `reactive`, `signal`, `computed`, `mount`, and `hydrateIslands`.

## Hydrating Islands in the Browser

```javascript
// public/islands/boot.js
import PomodoroTimer, { hydrateIslands } from "./pomodoro.js";
import KanbanFilter from "./kanban_filter.js";
import KanbanColumn from "./kanban_column.js";

hydrateIslands({
  PomodoroTimer,
  KanbanFilter,
  KanbanColumn,
});
```
