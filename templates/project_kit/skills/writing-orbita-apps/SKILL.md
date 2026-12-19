---
name: writing-orbita-apps
description: Use when adding or changing routes, middleware, validation, templates or modules in an Orbita (`ob`) TypeLua project. Covers layout, routing, input validation and the commands that check your work.
---

# Writing Orbita apps

Look things up before guessing an API: `ob docs ob:router`, `ob docs typelua`, `ob docs templates`,
and `ob search <term>`. Full guides: https://k-wrk.github.io/Orbita/llms.txt

## Generate first, edit second

Before you create a file by hand, find the generator for it. Run it, run `ob test`, then edit the output.

| I want | Run |
| :--- | :--- |
| a feature with model, service and routes | `ob g app <name>` |
| a page or endpoint | `ob g route <app>/<path>` |
| a reusable piece of a page | `ob g component <app>/<name>` |
| a table with its model and test | `ob g model <Name> field:type...` |
| CRUD with validation, routes and migration | `ob g resource <name> field:type...`, then `ob resource apply` |
| sign in, register, sign out | `ob g auth` |
| a schema change | `ob g migration <name>` |
| translations | `ob g locale <lang>` |
| an icon | `ob g icon <name>` |
| a project command | `ob g command <name>` |

Edit only what is specific to the project. Do not rewrite a generated file from scratch; if the shape changes,
generate again and merge. If no generator covers the case, write it by hand and say so.

## Layout

- Features live in `src/apps/<name>/` (`model.tyl`, `routes.tyl` or `routes/`, `middleware.tyl`,
  `*_test.tyl`). Scaffold one with `ob g app <name>`, a route with `ob g route <app>/<path>`.
- Import project code with the alias: `require("@src/apps/items/model")`. A relative
  `require("./x")` resolves against the calling file and cannot leave the project.
- `ob.toml` is build-time (scripts, permissions, `[paths]`); `config.toml` is runtime. Never
  hard-code secrets: use `${APP_SECRET}`-style placeholders and `config.local.toml`.

## Rules of the language

- `~=` is not-equal, never `!=`. Only `false` and `nil` are falsy. Arrays start at 1.
- Use `local` everywhere. Inline conditional: `local x = if ok then a else b`.

## Routes

```lua
local router = require("ob:router")
local app = router.new()

app:get("/api/v1/items/:id", function(ctx)
    local item = Items:find(ctx.params.id)
    if not item then return ctx:problem(404, "item not found") end
    return ctx:json(item)
end)
```

- Validate every input. `ctx:validate` returns `(data, errs, codes)`: `data` holds only the declared
  fields, `errs` maps field names to messages and `codes` to the rule that failed (`data` is `nil` when it fails).
  A field with `integer`, `number` or `boolean` comes back as that type, not as text.

  ```lua
  local data, errs, codes = ctx:validate({ name = "required|min:2|max:120", seats = "integer|min_value:1" })
  if errs then
      return ctx:problem(422, "invalid body", { code = "validation_failed", errors = errs, codes = codes })
  end
  ```

  Rules: `required`, `required_if:other,value`, `min`, `max`, `min_value`, `max_value`, `number`, `integer`, `boolean`,
  `in:a,b`, `email`, `url`, `uuid`, `date`, `datetime`, `slug`, `phone`, `pattern:regex`, `same:other`, `after:other`.

  Never trust `ctx.body` or `ctx.query` directly.
- HTML forms need CSRF: keep `router.csrf()` enabled. Passwords: `ob:crypto` (Argon2id).
  Sessions and tokens: `ob:auth`.
- `ob routes` prints the registered routing table. If a route is missing, start there.

- Uploads: `ctx:upload(field, { max_size, types })` returns the file or a problem+json answer to return; the type is
  read from the bytes. Dates: `ob:time`. Fetch callers get JSON errors: `ctx:problem(status, detail, { code = ... })`.
- `ob lint` knows the sharp edges (W004 to W008): `Model:delete(id)` removes nothing (use `destroy`), a loop variable
  named `t`, a key written twice in a table, `form.submit()`.

## Before you say it is done

```bash
ob fmt --check && ob lint && ob test && ob doctor
```
