---
title: Orbita — The All-in-One Platform for TypeLua
hide:
  - navigation
  - toc
---

<div class="orb-hero-split">
  <div class="orb-hero-left">
    <div class="orb-badge">v0.9.26 • TypeLua</div>
    <h1>A fast, batteries-included platform for <span class="orb-hero-accent">TypeLua</span>.</h1>
    <p class="orb-subtitle">
      <strong>TypeLua (<code>.tyl</code>)</strong> is modern Lua with optional static typing — 100% Lua-compatible with zero build step. Orbita pairs it with clean <code>.html</code> templates, reactive Islands, SQLite/Postgres/MySQL, durable workflows, and single-file executables.
    </p>
    <div class="orb-actions">
      <a class="orb-btn orb-btn-primary" href="getting-started/quickstart/">Get Started →</a>
      <a class="orb-btn orb-btn-secondary" href="typelua/">Learn TypeLua</a>
      <a class="orb-btn orb-btn-secondary" href="fullstack/">Fullstack Guide</a>
      <a class="orb-btn orb-btn-secondary" href="https://k-wrk.github.io/orbita-bench/">Benchmarks</a>
    </div>
    <div class="orb-hero-meta">
      <span>Zero Node.js required</span>
      <span>Single-file binary deploy</span>
      <span>Deno-style permissions</span>
    </div>
  </div>

  <div class="orb-hero-code">
    <div class="orb-hero-code-bar">
      <span>src/apps/posts/routes/posts/[id].tyl</span>
      <span>TypeLua</span>
    </div>
    <pre><code><span class="orb-kw">local</span> cache = <span class="orb-kw">require</span>(<span class="orb-str">"ob:cache"</span>)
<span class="orb-kw">local</span> Posts = <span class="orb-kw">require</span>(<span class="orb-str">"@src/apps/posts/model"</span>)

<span class="orb-kw">return</span> {
  load = <span class="orb-kw">function</span>(ctx)
    <span class="orb-kw">local</span> id: <span class="orb-ty">string</span> = ctx.params.id
    <span class="orb-kw">local</span> post = cache.remember(<span class="orb-str">"post:"</span> .. id, 300, <span class="orb-kw">function</span>()
      <span class="orb-kw">return</span> Posts:find(id)
    <span class="orb-kw">end</span>)

    <span class="orb-kw">if not</span> post <span class="orb-kw">then</span>
      <span class="orb-kw">return</span> ctx:not_found()
    <span class="orb-kw">end</span>

    <span class="orb-kw">return</span> { post = post }
  <span class="orb-kw">end</span>,
}</code></pre>
  </div>
</div>

### Install `ob` in seconds

=== "macOS / Linux"

    ```bash
    curl -fsSL https://k-wrk.github.io/Orbita/install.sh | sh
    ob --version
    ```

=== "Windows (PowerShell)"

    ```powershell
    irm https://k-wrk.github.io/Orbita/install.ps1 | iex
    ob --version
    ```

=== "Cargo"

    ```bash
    cargo install --git https://github.com/k-wrk/Orbita.git orbita-cli
    ob --version
    ```

=== "From Source"

    ```bash
    git clone https://github.com/k-wrk/Orbita.git
    cd Orbita
    cargo install --path .
    ```

---

<h2 class="orb-section-title">Write clean TypeLua. Ship a single binary.</h2>
<p class="orb-section-desc">
  From paired <code>.tyl</code> + <code>.html</code> views and multi-driver SQL to reactive Islands and standalone executables — everything works out of the box.
</p>

=== "Server-Rendered Page"

    ```lua
    -- Controller (src/apps/posts/routes/index.tyl)
    local Posts = require("@src/apps/posts/model")

    return {
        load = function(ctx)
            local posts = Posts
                :select({ "posts.id", "posts.title", "users.name as author" })
                :join("users", "users.id", "posts.author_id")
                :order_by("posts.id", "desc")
                :all()
            return { posts = posts }
        end,
    }
    ```

    ```html
    <!-- View Template (src/apps/posts/routes/index.html) -->
    <h1>Latest Posts</h1>
    @for (post in posts) {
      <article>
        <h2><a href="/posts/{{ post.id }}">{{ post.title }}</a></h2>
        <p>By {{ post.author }}</p>
      </article>
    } @empty {
      <p>No posts published yet.</p>
    }
    ```

=== "SQLite, Postgres & MySQL"

    ```lua
    -- Works identically on SQLite, PostgreSQL, and MySQL via config.toml / DATABASE_URL
    local db = require("ob:db")
    local conn = db.default()

    local Users = conn:table("users", {
        id = db.integer():primary_key():auto_increment(),
        name = db.text():not_null(),
        email = db.text():not_null():unique(),
    })

    conn:create_tables(Users)
    Users:create({ name = "Ada Lovelace", email = "ada@orbita.dev" })
    ```

=== "Reactive Islands"

    ```lua
    -- src/islands/counter.luax (auto-compiled to ES Modules in --watch & build)
    return function(props: { initial: number? })
        local state = reactive({ count = props.initial or 0 })
        return (
            <button onClick={function() state.count += 1 end}>
                Clicks: {tostring(state.count)}
            </button>
        )
    end
    ```

=== "Auth & Policies"

    ```lua
    local auth = require("ob:auth")

    auth.define("edit-post", function(user, post)
        return user ~= nil and (user.role == "admin" or user.id == post.author_id)
    end)

    local token = auth.jwt_sign({ sub = 42, role = "admin" }, nil, { ttl = 3600 })
    local payload, err = auth.jwt_verify(token)
    ```

=== "Single-File Binary"

    ```bash
    # Compiles runtime + TypeLua + .html templates + public/ into one executable
    ob build src/main.tyl --compile -o dist/my-app
    APP_ENV=production PORT=8080 ./dist/my-app
    ```

---

<h2 class="orb-section-title">Everything you need, built into <code>ob</code></h2>
<p class="orb-section-desc">
  Inspired by the clarity of Elixir, the fullstack ergonomics of Laravel and Django, the security of Deno, and the single-binary distribution of Go.
</p>

<div class="orb-grid">
  <a class="orb-card" href="typelua/">
    <span class="orb-card-tag">Language</span>
    <h3>TypeLua (.tyl)</h3>
    <p>Gradually typed Lua with inline conditionals, string interpolation, <code>ob.class()</code> OOP, and native JIT speed — 100% compatible with <code>.lua</code>.</p>
  </a>

  <a class="orb-card" href="fullstack/">
    <span class="orb-card-tag">Fullstack Web</span>
    <h3>Router, Templates &amp; Islands</h3>
    <p>File-based &amp; fluent routing, paired <code>.tyl</code> + <code>.html</code> views, reactive Islands with <code>reactive()</code>/<code>signal()</code>, and automatic Live Reload.</p>
  </a>

  <a class="orb-card" href="stdlib/db/">
    <span class="orb-card-tag">Database</span>
    <h3>SQLite, Postgres &amp; MySQL</h3>
    <p>Declarative tables, ActiveRecord CRUD, fluent <code>JOIN</code> queries, transactional SQL migrations with <code>rollback</code> and <code>seed</code>.</p>
  </a>

  <a class="orb-card" href="stdlib/cache/">
    <span class="orb-card-tag">Performance</span>
    <h3>Three-Layer Caching</h3>
    <p>In-memory compiled templates, HTTP <code>ETag</code>/<code>304</code> + <code>{{ asset() }}</code>, and <code>ob:cache</code> with Memory, SQLite (Solid Cache), and Redis drivers.</p>
  </a>

  <a class="orb-card" href="stdlib/auth/">
    <span class="orb-card-tag">Security &amp; Auth</span>
    <h3>JWT, Argon2id &amp; Policies</h3>
    <p>Built-in <code>ob:auth</code> (HS256 JWT, signed cookies, Gates), <code>ob g auth</code> scaffolding, CSRF/CORS/Rate Limit, and Deno-style <code>--allow-*</code> permissions.</p>
  </a>

  <a class="orb-card" href="tooling/build-compile/">
    <span class="orb-card-tag">Distribution</span>
    <h3>Single Binary + DX Tooling</h3>
    <p>Ship one executable with <code>ob build --compile</code>, inspect apps with <code>ob console</code> &amp; <code>/__orbita/debug</code>, plus built-in <code>fmt</code>, <code>lint</code>, <code>lsp</code>, and <code>ob tailwind</code>.</p>
  </a>
</div>
