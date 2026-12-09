# Embedded Assets & HTML Rendering (`ob:embed`, `ob:html`)

## Introduction

Orbita makes building self-contained web apps and CLI tools effortless by unifying how templates and static files are read across development and production:
- **`ob:embed`** reads bundled assets transparently from disk in `ob run` and from RAM inside `ob build --compile` executables.
- **`ob:html`** powers Orbita's server-side `.html` template engine, content-hashed asset URLs (`asset()`), reactive Island hydration tags (`island()`), and automatic XSS escaping.

---

## `ob:embed` — Go-Style Embedded Files

Any files matching `[embed].include` in `ob.toml` (or `--embed` CLI flags) are packed directly into your compiled binary. Read them anywhere with **zero `--allow-read` permission required in production**:

| Function | Returns | Description |
| :--- | :--- | :--- |
| `embed.read(rel_path)` | `string` | Reads the file from disk (dev) or from the embedded bundle (compiled binary). |
| `embed.exists(rel_path)` | `boolean` | Checks whether the embedded/local file exists. |
| `embed.list()` | `{ string }` | Returns a sorted list of all embedded asset paths. |

```lua
local embed = require("ob:embed")
local json  = require("ob:json")

if embed.exists("locales/pt-BR.json") then
    local catalog = json.decode(embed.read("locales/pt-BR.json"))
    print(catalog.welcome)
end
```

---

## `ob:html` — Server-Side Rendering, Assets & Islands

While paired routes (`index.tyl` + `index.html`) render templates automatically, you can also invoke `ob:html` directly inside services, emails, HTMX/partial responses, or custom components:

### Rendering `.html` Templates (`html.template` & `html.render_template`)
`html.template(rel_path, data?)` compiles the template once into Orbita's **Layer 1 RAM Cache** and renders it with automatic HTML escaping:

```lua
local html = require("ob:html")

-- Render a reusable HTML partial (great for email bodies or HTMX fragments)
local fragment = html.template("src/apps/issues/components/badge/badge.html", {
    label = "URGENT",
    tone  = "red",
})

-- Render an inline template string
local greeting = html.render_template(
    "<p>Hello, <strong>{{ name }}</strong>!</p>",
    { name = "Ada" }
)
```

### Content-Hashed Static Assets (`html.asset`)
`html.asset(path)` computes a fast content hash of a file in `public/` and returns a cache-busted URL (automatically available as `{{ asset('...') }}` inside all `.html` templates):

```lua
local css_url = html.asset("styles.css")
--> "/public/styles.css?v=9f3a1c2d"
```

When served via `app:static("/public", "public")`, Orbita sends `Cache-Control: public, max-age=31536000, immutable` for `?v=...` URLs so browsers cache assets permanently until their content changes.

### Mounting Reactive Islands (`html.island`)
Use `html.island(component_name, props?, fallback?)` to emit a server-rendered hydration slot for a client-side Island compiled from `.luax`:

```lua
local island_html = html.render(html.island("QuickNotes", {
    initial_count = #issues,
}, "Loading quick notes..."))
```

In your sibling `.html` template, inject it with triple braces `{{{ island_html }}}` so the wrapper `<div>` isn't double-escaped.

### Escaping & Raw HTML (`html.escape`, `html.raw`, `html.jsx`, `html.render`)

```lua
local html = require("ob:html")

-- Escape untrusted strings manually
local safe = html.escape("<script>alert(1)</script>")
--> "&lt;script&gt;alert(1)&lt;/script&gt;"

-- Programmatic VNode construction (used by .luax)
local node = html.jsx("div", { class = "alert" }, {
    "Safe text ",
    html.raw("<strong>Trusted bold</strong>"),
})
print(html.render(node))
```
