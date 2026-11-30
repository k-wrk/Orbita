---
title: Orbita (ob) — All-in-One Runtime for Lua
hide:
  - navigation
  - toc
---

<div class="orb-hero">
  <div class="orb-badge">v0.2.0 • Luau + Rust + Tokio</div>
  <h1>The <span class="orb-hero-gradient">all-in-one</span> runtime for Lua.</h1>
  <p class="orb-subtitle">
    Run modern Lua with optional typing, native speed, Deno-style security permissions, bundled SQLite, a decentralized package manager, and Go-style single-file executables.
  </p>
  <div class="orb-actions">
    <a class="orb-btn orb-btn-primary" href="getting-started/quickstart/">Get Started →</a>
    <a class="orb-btn orb-btn-secondary" href="stdlib/overview/">Explore ob:* API</a>
    <a class="orb-btn orb-btn-secondary" href="https://github.com/k-wrk/Orbita">GitHub</a>
  </div>
  <div class="orb-pills">
    <span class="orb-pill">Embedded Luau VM</span>
    <span class="orb-pill">--allow-* Permissions</span>
    <span class="orb-pill">Bundled SQLite</span>
    <span class="orb-pill">Single-File Binary + Embed</span>
    <span class="orb-pill">.luax SSR + JS Target</span>
  </div>
</div>

### Install `ob` in seconds

=== "Cargo (Git)"

    ```bash
    cargo install --git https://github.com/k-wrk/Orbita.git
    ob --version
    ```

=== "From Source"

    ```bash
    git clone https://github.com/k-wrk/Orbita.git
    cd Orbita
    cargo install --path .
    ```

=== "First Project"

    ```bash
    mkdir my-app && cd my-app
    ob init my-app
    ob run src/main.tyl
    ```

---

<h2 class="orb-section-title">Write less. Ship everything in a single binary.</h2>
<p class="orb-section-desc">
  From an HTTP server with JSX in Lua to a standalone executable with embedded assets — no <code>LUA_PATH</code> configuration or external dependencies required.
</p>

=== "HTTP + .luax SSR"

    ```lua
    -- src/server.luax
    local http = require("ob:http")

    local function Page(props: { title: string })
        return (
            <html>
                <body>
                    <h1>{props.title}</h1>
                    <p>Rendered directly in Orbita's Luau VM.</p>
                </body>
            </html>
        )
    end

    http.serve({ port = 3000 }, function(req)
        return <Page title="Orbita Fullstack" />
    end)
    ```

    ```bash
    ob run --allow-net=127.0.0.1:3000 src/server.luax
    ```

=== "Bundled SQLite"

    ```lua
    -- src/db.tyl
    local sqlite = require("ob:sqlite")
    local json = require("ob:json")

    local db = sqlite.open(":memory:")
    db:exec("CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT)")
    db:exec("INSERT INTO users (name) VALUES (?)", { "Ada Lovelace" })

    local rows = db:query("SELECT id, name FROM users")
    print(json.encode(rows))
    db:close()
    ```

    ```bash
    ob run src/db.tyl
    ```

=== "Test Runner"

    ```lua
    -- src/math_test.tyl
    describe("Typed Math", function()
        test("adds two numbers", function()
            local function add(a: number, b: number): number
                return a + b
            end
            expect(add(2, 3)).to_be(5)
        end)
    end)
    ```

    ```bash
    ob test
    ```

=== "Single-File Binary + Embed"

    ```lua
    -- src/app.tyl
    local embed = require("ob:embed")
    local html: string = embed.read("assets/index.html")
    print(html)
    ```

    ```bash
    # Compiles runtime + code + assets/** into a single executable
    ob build src/app.tyl --compile -o dist/my-app
    ./dist/my-app
    ```

=== "Compile to JS"

    ```lua
    -- src/card.luax
    function Card(props: { title: string })
        local msg: string = "Card: " .. props.title
        return <section class="card"><h2>{msg}</h2></section>
    end
    ```

    ```bash
    ob build src/card.luax --target js -o dist/card.js
    ```

---

<h2 class="orb-section-title">Everything you need, built into <code>ob</code></h2>
<p class="orb-section-desc">
  The ergonomics of Bun, the security model of Deno, the single-binary distribution of Go, and Gleam-inspired web compilation.
</p>

<div class="orb-grid">
  <a class="orb-card" href="runtime/typelua/">
    <span class="orb-card-tag">Runtime</span>
    <h3>Lua with Gradual Typing</h3>
    <p>Embedded Luau VM with fast execution, native standard Lua (<code>.lua</code>) support, and the typed <code>.tyl</code> (TypeLua) extension.</p>
  </a>

  <a class="orb-card" href="runtime/permissions/">
    <span class="orb-card-tag">Security</span>
    <h3>Deno-Style Permissions</h3>
    <p>Zero system access by default. Grant fine-grained filesystem, network, env, or subprocess permissions with <code>--allow-*</code>.</p>
  </a>

  <a class="orb-card" href="stdlib/overview/">
    <span class="orb-card-tag">Batteries Included</span>
    <h3>Native ob:* Stdlib</h3>
    <p>HTTP server/client, bundled SQLite, JSON, FS, SHA-256 crypto, Path, Env, Process, Embed, and HTML SSR — all written in Rust.</p>
  </a>

  <a class="orb-card" href="package-manager/packages/">
    <span class="orb-card-tag">Packages</span>
    <h3>Decentralized Package Manager</h3>
    <p>Install directly from GitHub with <code>ob add</code>, content-addressable global cache with hardlinks, and SHA-256 verification via <code>ob.lock</code>.</p>
  </a>

  <a class="orb-card" href="tooling/build-compile/">
    <span class="orb-card-tag">Distribution</span>
    <h3>Single Binary + Embed</h3>
    <p>Ship self-contained executables with <code>ob build --compile</code> and read bundled assets from memory via <code>ob:embed</code>.</p>
  </a>

  <a class="orb-card" href="fullstack/luax/">
    <span class="orb-card-tag">Fullstack Web</span>
    <h3>.luax (JSX) + JS Target</h3>
    <p>Write declarative HTML-like components inside Lua for server-side rendering or compile directly to modern JavaScript.</p>
  </a>
</div>
