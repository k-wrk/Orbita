# Request Lifecycle

## Introduction

When using any tool in the "real world", you feel more confident if you understand how that tool works under the hood. Application development is no different. When you understand how your framework boots, routes traffic, runs middlewares, renders templates, and handles errors, debugging stops feeling like guesswork and performance tuning becomes straightforward.

The goal of this document is to give you a complete, high-level overview of how **Orbita** handles an HTTP request from the moment bytes arrive on the TCP socket until the response is flushed back to the browser.

Unlike traditional PHP-FPM or CGI runtimes that tear down and re-initialize your entire application on every single HTTP request, Orbita runs a **persistent, multi-threaded Rust server (Tokio + Hyper)** hosting a warm **TypeLua JIT virtual machine**. Your route tree, compiled `.html` templates, database connection pools, and in-memory caches are initialized once at startup and stay hot in memory across thousands of requests per second.

---

## Lifecycle Overview

Every incoming HTTP request travels through a predictable six-stage pipeline:

![Orbita End-to-End Request Lifecycle](../assets/diagrams/request-lifecycle.svg)

Let's walk through each stage in detail so you know exactly where your code runs and where Orbita's built-in optimizations kick in.

---

## Stage 1: Entry Point & Server Boot (`src/main.tyl`)

When you run `ob run dev` (during development) or execute a compiled binary built with `ob build --compile` (in production), Orbita executes your application's entry point — by convention, `src/main.tyl`.

At boot time, your entry point performs four responsibilities:

1. **Loads configuration** from `config.toml` and environment variables (`APP_ENV`, `APP_SECRET`, `PORT`, `DATABASE_URL`).
2. **Creates the router instance** (`local app = router.new()`), which allocates the internal Radix Tree and middleware chain.
3. **Registers global middlewares, static directories, and route modules** (`app:use(...)`, `app:static(...)`, `app:mount_dir(...)`).
4. **Starts the Hyper HTTP server** (`http.serve({ host = ..., port = ... }, app:handler())`), handing off control to Tokio's async I/O event loop.

```lua
-- src/main.tyl
local http = require("ob:http")
local create_app = require("@src/app")

local app = create_app()
local port = tonumber(os.getenv("PORT")) or 3000

print("Listening on http://127.0.0.1:" .. port)
http.serve({
    host = "0.0.0.0",
    port = port,
}, app:handler())
```

!!! tip "Keep `create_app()` in `src/app.tyl`"
    Separating router construction (`src/app.tyl`) from `http.serve(...)` (`src/main.tyl`) is a best practice borrowed from modern web frameworks. It lets your test suite (`ob test`) import `create_app()` and fire requests through `app:test_request("GET", "/...")` in memory without opening a TCP port.

---

## Stage 2: HTTP Ingestion & Built-in Protection

When a client opens a connection, Orbita's **Hyper 1.x** HTTP engine handles both **HTTP/1.1** (with Keep-Alive and chunked transfer encoding) and **HTTP/2** multiplexing natively in Rust.

Before a single line of TypeLua code executes, Hyper enforces three protective boundaries automatically:

- **Slowloris Protection (`header_read_timeout = 15s`)**: Clients that drip-feed incomplete HTTP headers to tie up server connections are disconnected automatically after 15 seconds.
- **Body Size Limit (`max_body_size`, default `10 MiB`)**: Requests whose payload exceeds your configured limit are rejected immediately with `413 Payload Too Large` without buffering gigabytes into memory.
- **Graceful Shutdown**: When the process receives `SIGINT` (`Ctrl+C`) or `SIGTERM` (from Docker, Kubernetes, or systemd), Hyper stops accepting new connections and waits for all in-flight requests to finish cleanly before exiting.

---

## Stage 3: Rust Fast Paths (`/__orbita/*` & Static Assets)

Next, Orbita checks two **zero-overhead Rust fast paths** that bypass the TypeLua VM entirely:

### Development Endpoints (`/__orbita/*`)
When running in development mode (`APP_ENV != "production"`), Orbita serves two internal diagnostics endpoints:
- `/__orbita/reload` — Server-Sent Events / live-reload heartbeat used by `ob run --watch` to refresh your browser automatically whenever a `.tyl`, `.html`, `.css`, or Island file changes.
- `/__orbita/debug` — The built-in **Dev Profiler** showing every registered route, cache statistics, active database driver, and environment metadata.

In production (`APP_ENV=production`), these internal endpoints are disabled automatically.

### Static Assets (`app:static`)
If the request method is `GET` or `HEAD` and matches a directory registered via `app:static("/public", "public")`, Rust serves the file directly from disk (or from the embedded bundle inside a compiled binary):

- Computes and caches a content-based **`ETag`** (Layer 2 HTTP Cache).
- If the browser sends a matching `If-None-Match` header, Orbita replies immediately with **`304 Not Modified`** and a 0-byte body.
- When paired with the `{{ asset('app.css') }}` template helper (which appends `?v=<content-hash>`), Orbita automatically emits `Cache-Control: public, max-age=31536000, immutable` so browsers cache your CSS, JS, and images aggressively without ever serving stale files after a deploy.

---

## Stage 4: Request Context (`ctx`) & Middleware Pipeline

If the request is dynamic, Orbita constructs **one shared `ctx` table** representing the current HTTP request and passes it sequentially through every middleware registered with `app:use(fn)`.

Each middleware receives `(ctx, next)`:
- Code **before** `local res = next()` runs on the way **in** (authentication, CSRF validation, rate limiting, request timing).
- Calling `next()` invokes the next middleware in the chain — or, once all middlewares have run, the matched route handler.
- Code **after** `next()` runs on the way **out** (attaching response headers, logging status codes and latency, recording Prometheus metrics).
- Returning a response **without calling `next()`** short-circuits the pipeline immediately (for example, returning `401 Unauthorized` or `429 Too Many Requests`).

```lua
-- Example: Request timing & logging middleware
app:use(function(ctx, next)
    local started = os.clock()
    local res = next()
    local ms = math.floor((os.clock() - started) * 1000)
    print(string.format("%s %s -> %d (%dms)", ctx.method, ctx.path, res.status or 200, ms))
    return res
end)
```

### Shared State Across Middlewares and Views
Because Orbita passes the **exact same `ctx` table** through every middleware and into your route handler, attaching properties to `ctx` is the idiomatic way to share per-request state:

```lua
-- Auth middleware attaches the logged-in user once
app:use(function(ctx, next)
    ctx.user = auth.current_user(ctx)
    return next()
end)
```

Downstream, every `load(ctx)`, `action(ctx)`, programmatic handler, and `.html` template (`{{ ctx.user.name }}`) sees `ctx.user` automatically — with zero global mutable state leaking between concurrent requests.

!!! warning "Middleware Registration Order Matters"
    Register protective middlewares **first** so invalid, abusive, or preflight requests fail before touching your database or session store:
    1. `router.security_headers()`
    2. `router.cors(...)`
    3. `router.rate_limit(...)`
    4. `router.csrf(...)`
    5. Your application's authentication / tenant middleware

---

## Stage 5: Radix Route Resolution & Handler Execution

Once the middleware pipeline reaches the core router, Orbita matches `ctx.path` against its compiled **Radix Tree** in $O(\text{segments})$ time — meaning route lookup speed stays constant whether your app has 5 routes or 5,000 routes.

### Precedence Rules
Route matching is completely deterministic regardless of file or registration order:

1. **Exact static segments** always win (`/issues/new` beats `/issues/:id`).
2. **Dynamic parameter segments** come next (`/issues/[id].tyl` or `/issues/:id`). Matched values are populated in `ctx.params.id`.
3. **Catch-all wildcards** have the lowest priority (`/docs/[...slug].tyl` or `/docs/*slug`), capturing the remaining path into `ctx.params.slug`.

### Paired File-Based Routes vs. Programmatic Routes
Orbita supports both styles seamlessly in the same application:

- **Paired File-Based Routes (`src/apps/<feature>/routes/`)**:
  - On `GET` requests, Orbita calls `load(ctx)` in `page.tyl`. If `load(ctx)` returns a plain Lua table, Orbita renders the sibling `page.html` template with that table as its data context, then wraps the rendered HTML inside every parent `_layout.html` (`<slot />`) walking up the directory tree.
  - On `POST`, `PUT`, `PATCH`, or `DELETE` requests, Orbita calls `action(ctx)` in `page.tyl`. Typically `action(ctx)` validates input, mutates state, sets a flash message (`ctx:flash("success", "Saved!")`), and redirects (`ctx:redirect("/issues")`) using the Post/Redirect/Get pattern.
- **Programmatic Routes (`app:get`, `app:post`, `app:group`)**:
  - Ideal for JSON REST APIs (`--api` projects) or webhooks. The handler receives `ctx` directly and returns `ctx:json(...)`, `ctx:html(...)`, `ctx:text(...)`, or `ctx:redirect(...)`.

---

## Stage 6: Error Boundaries & Response Finalization

### Handling `404 Not Found`
If no route matches the incoming path, Orbita looks for a custom `_404.html` (or `_404.tyl`) file in your mounted routes directory. If found, it renders your branded 404 page with status `404`; otherwise it returns a clean plain-text `404 Not Found`.

### Handling Uncaught Errors (`500 Internal Server Error`)
Whenever a route handler, middleware, database query, or template throws an uncaught runtime error, Orbita catches it cleanly so a single failing request **never crashes the server process**:

- **In Development (`APP_ENV != "production"`)**:
  - Orbita logs a **Rust-style colored diagnostic** (`error[DatabaseError]`, `--> file.tyl:line`, source snippet with `^^^` carets, and clean stack trace) to your terminal.
  - In the browser, Orbita renders the interactive **Orbita Error Debugger** (inspired by Laravel Ignition), complete with clickable stack frames, a highlighted ±6-line source code viewer, and full Request Context (`Method`, `Path`, `Query`, `Route Params`).
  - For API clients sending `Accept: application/json`, Orbita returns a structured JSON error payload with `kind`, `error`, `file`, and `line`.
- **In Production (`APP_ENV=production`)**:
  - Stack traces, file paths, and source snippets are **never exposed to clients**.
  - Orbita logs the full error privately to `stderr`, renders your custom `_error.html` (if present) or a minimal `500 Internal Server Error`, and keeps serving traffic normally.

### Finalizing the Response
Before bytes leave the socket, Orbita merges any pending cookies (`ctx:set_cookie`), consumes and clears one-time flash messages, applies response headers attached by middlewares, and streams the final HTTP response back to the client.

---

## Next Steps

- Learn how to validate incoming forms and JSON payloads safely in **[Validation & Forms](validation.md)**.
- Lock down your application with CSRF, CSP, Rate Limiting, and Argon2id in **[Security & CSRF](security.md)**.
- Explore how Orbita's **3-Layer Cache** keeps pages sub-millisecond in **[Caching (`ob:cache`)](../stdlib/cache.md)**.
