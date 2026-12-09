# Validation & Forms

## Introduction

Validating incoming user data is one of the most important — and repetitive — parts of building any web application or JSON API. Left unchecked, malformed payloads cause cryptic database errors, subtle logic bugs, or security vulnerabilities like **mass-assignment**.

Orbita provides a clean, declarative validation engine built directly onto the request context via **`ctx:validate(rules)`**. Whether your route receives an HTML form submission (`application/x-www-form-urlencoded`), a JSON API request (`application/json`), or a multipart file upload (`multipart/form-data`), `ctx:validate(rules)` parses the payload, checks every rule, coerces numeric types automatically, and returns **only the explicitly declared fields** so unvalidated keys can never sneak into your database.

---

## Validation Quickstart

Let's walk through a complete example of validating a form submission in a paired route (`src/apps/issues/routes/issues/new.tyl`).

```lua
-- src/apps/issues/routes/issues/new.tyl
local Issues = require("@issues/model")

return {
    load = function(ctx)
        return {
            title = "New Issue",
            errors = nil,
            old = {},
        }
    end,

    action = function(ctx)
        local data, errs = ctx:validate({
            title       = "required|string|min:4|max:120",
            description = "required|string|min:10|max:5000",
            priority    = "required|in:low,medium,high,urgent",
        })

        if errs then
            -- Re-render the form with validation errors and preserved input
            return {
                title = "New Issue",
                errors = errs,
                old = ctx:form(),
            }
        end

        local issue = Issues:create({
            title       = data.title,
            description = data.description,
            priority    = data.priority,
            author_id   = ctx.user.id,
        })

        ctx:flash("success", "Issue #" .. issue.id .. " created!")
        return ctx:redirect("/issues/" .. issue.id)
    end,
}
```

Notice how clean the control flow is:

1. **`ctx:validate(rules)` returns two values**: `(data, errs)`.
2. When validation **passes**, `errs` is `nil` and `data` is a sanitized table containing **only** the keys declared in `rules`.
3. When validation **fails**, `data` is `nil` and `errs` is a table mapping each failing field name to a human-readable error message (for example, `{ title = "must be at least 4 characters", priority = "must be one of: low, medium, high, urgent" }`).

---

## Displaying Validation Errors in `.html` Templates

In your sibling template (`new.html`), you can render field-level error messages right beneath each input and re-populate the user's previous input using `old`:

```html
<form method="POST" action="/issues/new" class="space-y-4">
  <input type="hidden" name="_csrf" value="{{ ctx.csrf_token }}" />

  <div>
    <label for="title">Title</label>
    <input
      id="title"
      name="title"
      value="{{ old.title or '' }}"
      class="input"
    />
    @if (errors and errors.title) {
      <p class="text-sm text-red-600 mt-1">{{ errors.title }}</p>
    }
  </div>

  <div>
    <label for="priority">Priority</label>
    <select id="priority" name="priority" class="select">
      <option value="low">Low</option>
      <option value="medium">Medium</option>
      <option value="high">High</option>
      <option value="urgent">Urgent</option>
    </select>
    @if (errors and errors.priority) {
      <p class="text-sm text-red-600 mt-1">{{ errors.priority }}</p>
    }
  </div>

  <button type="submit" class="btn-primary">Create Issue</button>
</form>
```

!!! tip "Post / Redirect / Get (PRG) Pattern"
    Whenever `action(ctx)` succeeds, always return `ctx:redirect(...)` (status `303` / `302`) instead of rendering a template directly. That way, refreshing the browser won't accidentally re-submit the form and create duplicate records.

---

## Validating JSON APIs (`422 Unprocessable Entity`)

In REST API routes (`--api` projects or `/api/v1/*` endpoints), `ctx:validate(rules)` automatically detects `Content-Type: application/json`, parses the JSON body, and validates it using the exact same syntax:

```lua
app:post("/api/v1/products", function(ctx)
    local data, errs = ctx:validate({
        name     = "required|string|min:2|max:120",
        sku      = "required|string|min:3|max:40",
        price    = "required|number|min:0",
        stock    = "required|integer|min:0",
        category = "in:hardware,software,books",
    })

    if errs then
        return ctx:json({
            error  = "Validation failed",
            fields = errs,
        }, 422)
    end

    local product = Products:create(data)
    return ctx:json({ data = product }, 201)
end)
```

When a client sends `{ "name": "A", "price": -5 }`, Orbita immediately responds with HTTP `422 Unprocessable Entity`:

```json
{
  "error": "Validation failed",
  "fields": {
    "name": "must be at least 2 characters",
    "sku": "is required",
    "price": "must be at least 0",
    "stock": "is required"
  }
}
```

---

## Available Validation Rules

Rules are chained with a pipe (`|`) character. You can combine as many rules as needed on each field:

| Rule | Applies To | Description & Example |
| :--- | :--- | :--- |
| `required` | Any | Field must be present, non-`nil`, and non-empty (whitespace-only strings fail). |
| `string` | String | Ensures the value is a string (or converts scalar form inputs to string). |
| `number` | Number | Parses and coerces floating-point numbers (`"19.95"` → `19.95`). Rejects non-numeric strings. |
| `integer` / `int` | Integer | Parses and coerces whole numbers (`"42"` → `42`). Rejects decimals like `"3.14"`. |
| `boolean` / `bool` | Boolean | Accepts `true`, `false`, `"true"`, `"false"`, `"1"`, `"0"`, `"on"`, `"yes"`. |
| `email` | String | Validates standard email format (`user@domain.tld`). |
| `url` | String | Validates HTTP/HTTPS URLs (`https://example.com`). |
| `min:N` | String / Number | For strings: minimum character length. For numbers/integers: minimum numeric value. |
| `max:N` | String / Number | For strings: maximum character length. For numbers/integers: maximum numeric value. |
| `in:a,b,c` | String | Value must match one of the comma-separated allowed options (`in:open,closed`). |

### Optional Fields
Any field **without** `required` is treated as optional. If the field is absent or empty, Orbita skips the remaining rules for that field. If the user *does* supply a value, all remaining rules are enforced:

```lua
local data, errs = ctx:validate({
    email   = "required|email",
    website = "url|max:200", -- optional, but must be a valid URL if provided
})
```

---

## Mass-Assignment Protection

A classic vulnerability in web applications happens when developers pass raw request bodies directly into database inserts (`Users:create(ctx:json_body())`). An attacker could add `"role": "admin"` or `"is_verified": true` to their JSON payload and escalate privileges.

Orbita prevents this **by design**: `ctx:validate(rules)` acts as an **allow-list**. Even if the incoming request contains 20 extra fields, `data` will contain **only** the keys you explicitly listed in `rules`.

!!! warning "Reading Optional Unvalidated Fields"
    Because `ctx:validate(rules)` strips undeclared keys, every field you want in `data` should appear in your rules table — even if it only has `"string"` as its rule (e.g. `bio = "string|max:500"`). If you intentionally need the raw, unvalidated payload (for example, to re-populate a form after an error or to verify a webhook signature), use `ctx:form()`, `ctx:json_body()`, or `ctx.body`.

---

## Handling File Uploads (`multipart/form-data`)

When an HTML form includes `enctype="multipart/form-data"`, use `ctx:multipart()` to access both regular text fields and uploaded files safely:

```lua
local storage = require("ob:storage")

app:post("/profile/avatar", function(ctx)
    local form = ctx:multipart()
    local file = form.files and form.files.avatar

    if not file then
        return ctx:json({ error = "No avatar file uploaded" }, 400)
    end

    -- 1. Enforce size limit (e.g. 2 MiB)
    if #file.data > 2 * 1024 * 1024 then
        return ctx:json({ error = "Avatar must be smaller than 2 MB" }, 413)
    end

    -- 2. Enforce allowed MIME types
    local allowed = { ["image/png"] = true, ["image/jpeg"] = true, ["image/webp"] = true }
    if not allowed[file.content_type] then
        return ctx:json({ error = "Only PNG, JPEG, and WebP images are allowed" }, 415)
    end

    -- 3. Generate a safe filename (never trust file.filename directly!)
    local ext = file.content_type == "image/png" and "png" or "webp"
    local key = "avatars/user-" .. ctx.user.id .. "." .. ext
    storage.put(key, file.data)

    return ctx:json({ ok = true, path = key })
end)
```

!!! warning "Never Trust Client Filenames"
    An attacker can send a filename like `../../etc/passwd` or `shell.html`. Always generate your own storage key using a UUID or user ID, validate the MIME type, and configure `max_body_size` in `http.serve` to cap total upload sizes.

---

## Reusable Validation Helpers

When multiple routes (such as `POST /issues` and `PUT /issues/:id`) share the same validation rules, extract them into your feature's `service.tyl` or `rules.tyl` so your validation stays DRY:

```lua
-- src/apps/issues/rules.tyl
return {
    create = {
        title       = "required|string|min:4|max:120",
        description = "required|string|min:10|max:5000",
        priority    = "required|in:low,medium,high,urgent",
    },
    comment = {
        body = "required|string|min:2|max:2000",
    },
}
```

Then import it cleanly with your module alias:

```lua
local Rules = require("@issues/rules")
local data, errs = ctx:validate(Rules.create)
```
