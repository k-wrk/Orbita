# Validation, Forms & File Uploads

Reliable input validation is the foundation of every web app and JSON API. Orbita provides a declarative Laravel-inspired validator (`ctx:validate(rules)`), built-in CSRF protection, one-shot flash messages, and binary-safe `multipart/form-data` file uploads — all implemented natively in Rust.

---

## Declarative Validation with `ctx:validate(rules)`

`ctx:validate(rules)` automatically inspects the request body — whether it arrived as an **HTML form** (`application/x-www-form-urlencoded`), a **JSON payload** (`application/json`), or a **multipart form** (`multipart/form-data`).

It returns a tuple `(data, errs)`:
- On success: `data` contains the validated fields and `errs` is `nil`.
- On failure: `data` is `nil` and `errs` is a map of `{ field_name = "error message" }`.

```lua
local data, errs = ctx:validate({
    title = "required|min:3|max:120",
    email = "required|email",
    priority = "in:low,medium,high",
    age = "number",
})

if errs then
    return ctx:json({ errors = errs }, 422)
end
```

### Supported Validation Rules

Combine multiple rules with `|`:

| Rule | Example | Behavior |
| :--- | :--- | :--- |
| `required` | `"required"` | Value must be present and non-empty after trimming. |
| `min:N` | `"min:3"` | String length must be at least `N` characters. |
| `max:N` | `"max:120"` | String length must be at most `N` characters. |
| `email` | `"email"` | Must match a valid email format (`local@domain.tld`). |
| `number` | `"number"` | Must parse cleanly as a numeric value. |
| `in:a,b,c` | `"in:low,medium,high"` | Value must be one of the comma-separated options. |

!!! warning "`ctx:validate` returns only declared fields"
    By design (preventing mass-assignment vulnerabilities), `data` returned by `ctx:validate(rules)` contains **only the keys listed in `rules`**. If you have optional unvalidated fields (like `description` or `price`), either add them to `rules` or read them explicitly from `ctx:form()` / `ctx:json_body()`.

---

## HTML Forms: Post-Redirect-Get (PRG) + CSRF + Flash

For fullstack `--web` apps, the gold standard for form submissions is the **Post-Redirect-Get (PRG)** pattern with **`303 See Other`**, CSRF protection, and one-shot `ctx:flash(...)` messages:

**`src/apps/posts/routes/posts/new.html`**

```html
<form method="POST" action="/posts/new">
  <!-- Required when router.csrf() middleware is enabled -->
  <input type="hidden" name="_csrf" :value="csrf_token" />

  <label>
    Title
    <input type="text" name="title" required minlength="3" />
  </label>

  <label>
    Body
    <textarea name="body" rows="6" required minlength="10"></textarea>
  </label>

  <button type="submit">Publish Post</button>
</form>
```

**`src/apps/posts/routes/posts/new.tyl`**

```lua
local Posts = require("@src/apps/posts/model")

return {
    load = function(ctx)
        return {}
    end,

    action = function(ctx)
        local data, errs = ctx:validate({
            title = "required|min:3|max:120",
            body = "required|min:10",
        })

        if errs then
            ctx:flash("error", "Please check the highlighted fields and try again.")
            return ctx:redirect("/posts/new", 303)
        end

        local post = Posts:create({ title = data.title, body = data.body })
        ctx:flash("success", "Post published!")
        return ctx:redirect("/posts/" .. tostring(post.id), 303)
    end,
}
```

In your `_layout.html`, display one-shot flash messages — Orbita clears them automatically after the next response:

```html
@if (flash and flash.success) {
  <div class="alert success">{{ flash.success }}</div>
}
@if (flash and flash.error) {
  <div class="alert error">{{ flash.error }}</div>
}
```

---

## JSON API Validation (`422 Unprocessable Entity`)

In `--api` projects, return `422` with the structured `errs` table directly:

```lua
app:post("/api/v1/products", function(ctx)
    local body = ctx:json_body() or {}
    local data, errs = ctx:validate({
        sku = "required|min:3|max:32",
        name = "required|min:2|max:120",
    })
    if errs then
        return ctx:json({ error = "Validation failed", errors = errs }, 422)
    end

    local product = Products:create({
        sku = data.sku,
        name = data.name,
        price = tonumber(body.price) or 0,
    })
    return ctx:json({ product = product }, 201)
end)
```

---

## Binary-Safe File Uploads (`multipart/form-data`)

Read uploaded files via `ctx:files()`. Each file entry includes `filename`, `content_type`, `size`, and binary-safe `data`:

```html
<form method="POST" action="/upload" enctype="multipart/form-data">
  <input type="hidden" name="_csrf" :value="csrf_token" />
  <input type="file" name="avatar" accept="image/png,image/jpeg" required />
  <button type="submit">Upload</button>
</form>
```

```lua
local storage = require("ob:storage")

app:post("/upload", function(ctx)
    local files = ctx:files()
    local avatar = files and files["avatar"]
    if not avatar then
        return ctx:json({ error = "Missing file" }, 400)
    end
    if avatar.size > 2 * 1024 * 1024 then
        return ctx:json({ error = "Max file size is 2 MiB" }, 413)
    end

    local disk = storage.disk("local")
    disk:put("avatars/" .. avatar.filename, avatar.data)
    return ctx:json({ uploaded = avatar.filename, bytes = avatar.size }, 201)
end)
```

---

**Previous:** [← Request Lifecycle](lifecycle.md) · **Next:** [Security Deep Dive →](security.md)
