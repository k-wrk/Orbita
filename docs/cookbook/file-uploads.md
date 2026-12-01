# Recipe: Secure File Uploads (`multipart/form-data`)

Orbita handles binary-safe `multipart/form-data` uploads natively via `ctx:files()`, protected by `max_body_size` in `http.serve` (default 10 MiB, returning `413 Payload Too Large` automatically).

---

## Safe Upload Handler

Never trust the client-supplied `filename` directly when writing to disk (path traversal risk). Validate the MIME type and size, then generate a random storage filename with `crypto.random_hex`:

```lua
-- src/apps/uploads/routes/avatar.tyl
local fs     = require("ob:fs")
local path   = require("ob:path")
local crypto = require("ob:crypto")

local ALLOWED_MIME = {
    ["image/png"]  = ".png",
    ["image/jpeg"] = ".jpg",
    ["image/webp"] = ".webp",
}

local MAX_BYTES = 2 * 1024 * 1024 -- 2 MiB

local M = {}

function M.register(app)
    app:post("/api/v1/uploads/avatar", function(ctx)
        local files = ctx:files()
        local avatar = files.avatar
        if not avatar then
            return ctx:json({ error = "missing 'avatar' file field" }, 400)
        end

        if avatar.size == 0 or avatar.size > MAX_BYTES then
            return ctx:json({ error = "file must be between 1 byte and 2 MiB" }, 413)
        end

        local ext = ALLOWED_MIME[avatar.content_type]
        if not ext then
            return ctx:json({
                error = "unsupported media type",
                allowed = { "image/png", "image/jpeg", "image/webp" },
            }, 415)
        end

        local safe_name = crypto.random_hex(16) .. ext
        local dest = path.join("storage", "uploads", safe_name)

        fs.mkdir("storage/uploads")
        fs.write_file(dest, avatar.data)

        return ctx:json({
            filename     = safe_name,
            content_type = avatar.content_type,
            size         = avatar.size,
            url          = "/uploads/" .. safe_name,
        }, 201)
    end)
end

return M
```

### Testing with `curl`

```bash
curl -X POST http://127.0.0.1:8080/api/v1/uploads/avatar \
  -F "avatar=@photo.png;type=image/png"
```

### Required Permissions

Grant scoped write access only to your upload directory:

```bash
ob run --allow-net=0.0.0.0:8080 --allow-read=storage/uploads --allow-write=storage/uploads src/main.tyl
```
