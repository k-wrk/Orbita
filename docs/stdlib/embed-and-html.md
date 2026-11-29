# `ob:embed` & `ob:html`

## `ob:embed` (Go-Style Embedded Files)

Read static assets (HTML templates, SQL migrations, JSON configs, CSS) seamlessly across development and production:

- **In development (`ob run`):** reads directly from your project directory on disk.
- **In production (`ob build --compile`):** reads straight from the in-memory archive embedded inside the standalone executable — **no external files or `--allow-read` needed**.

### API

- `embed.read(rel_path)` — returns the embedded file contents as a string.
- `embed.exists(rel_path)` — returns `boolean`.
- `embed.list()` — returns a sorted array of all embedded asset paths.

```lua
local embed = require("ob:embed")

if embed.exists("assets/banner.txt") then
    print(embed.read("assets/banner.txt"))
end
```

---

## `ob:html` (SSR Engine for `.luax`)

Provides server-side HTML rendering for `.luax` and `.tylx` files:

- `html.jsx(tag, props?, children?)` — creates a VNode or invokes a function component.
- `html.render(node)` — recursively renders VNodes, fragments, and arrays to HTML with automatic text and attribute escaping.
- `html.escape(text)` — escapes `&`, `<`, `>`, `"`, and `'`.

```lua
local html = require("ob:html")

local node = html.jsx("div", { class = "alert" }, { "Safe against <script>" })
print(html.render(node))
-- <div class="alert">Safe against &lt;script&gt;</div>
```
