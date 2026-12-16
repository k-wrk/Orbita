# Unified File Storage (`ob:storage`)

`ob:storage` provides a clean, disk-based abstraction over **local filesystems** and **S3-compatible object stores** (AWS S3, Cloudflare R2, MinIO, DigitalOcean Spaces) using pure-Rust AWS Signature V4 — no external SDK required.

## Configuration (`config.toml` + Environment Variables)

Environment variables override `config.toml` automatically:

```toml
# config.toml
[storage]
default = "local"

[storage.disks.local]
driver = "local"
root = "storage/uploads"

[storage.disks.s3]
driver = "s3"
bucket = "my-app-uploads"
region = "auto" # "auto" for Cloudflare R2, or e.g. "us-east-1" for AWS
endpoint = "https://<account-id>.r2.cloudflarestorage.com"
force_path_style = true
```

Or configure via `.env` / environment variables:

```bash
FILESYSTEM_DISK=s3
S3_BUCKET=my-app-uploads
S3_REGION=us-east-1
S3_ENDPOINT=https://s3.us-east-1.amazonaws.com # optional for AWS
S3_ACCESS_KEY_ID=...
S3_SECRET_ACCESS_KEY=...
S3_FORCE_PATH_STYLE=false
```

---

## Usage

```lua
local storage = require("ob:storage")

-- Uses default disk (FILESYSTEM_DISK or config.toml)
local disk = storage.disk()

-- Or select a named disk explicitly
local s3 = storage.disk("s3")

disk:put("avatars/user-42.png", png_bytes, { content_type = "image/png" })

if disk:exists("avatars/user-42.png") then
    local bytes = disk:get("avatars/user-42.png")
end

local files = disk:list("avatars")
disk:delete("avatars/user-42.png")

-- Generate a temporary presigned URL (S3 / R2 / MinIO)
local download_url = s3:signed_url("invoices/2026-04.pdf", {
    expires_in = "15m",
    method = "GET",
})
```

> **Security:** Local disks automatically reject path traversal (`../`) and enforce `--allow-read` / `--allow-write`. S3 disks enforce `--allow-net` against the bucket host.

---

## Uploads: check, store, show

`ctx:upload(field, opts)` takes the file from a multipart form and checks it. It returns `file, nil`, or
`nil, response`, where `response` is a problem+json answer you return as it is.

```lua
local storage = require("ob:storage")

return {
    action = function(ctx)
        local file, refusal = ctx:upload("avatar", {
            max_size = "2mb",           -- bytes, or "500kb" / "2mb"
            types = { "image/*" },      -- see the table below
        })
        if refusal then return refusal end

        local key = "avatars/" .. ctx.user.id .. "." .. file.type:match("/(%w+)")
        storage.disk():put(key, file.data, { content_type = file.type })
        return ctx:redirect("/profile")
    end,
}
```

| Refusal | Status | `code` |
|---|---|---|
| No such file in the form (unless `required = false`) | 422 | `upload_missing` |
| Larger than `max_size` | 413 | `upload_too_large` |
| Content is not one of `types` | 415 | `upload_type_not_allowed` |

**The type comes from the bytes**, not from the file name or the `Content-Type` the browser sent: a script
renamed `photo.png` is refused. `file.type` is the type found; `file.content_type` is what the client claimed.
`image/*` means PNG, JPEG, GIF and WebP only. SVG can carry script, so it passes only when you list
`image/svg+xml` yourself. `text/csv`, `text/markdown` and `application/json` accept text content.

To show a stored image in the page, `storage.inline(bytes)` answers with the image, `X-Content-Type-Options:
nosniff` and a private cache. It serves raster images only and returns `nil, reason` for anything else (SVG
included):

```lua
GET = function(ctx)
    local resp, why = storage.inline(storage.disk():get("avatars/" .. ctx.params.name))
    return resp or ctx:not_found()
end
```

---

## Testing with `storage.fake()`

```lua
local storage = require("ob:storage")

test("stores uploaded avatar without touching disk or S3", function()
    storage.fake()

    local disk = storage.disk("s3")
    disk:put("avatars/1.png", "fake-png")
    assert(disk:exists("avatars/1.png") == true)
    assert(disk:get("avatars/1.png") == "fake-png")

    storage.restore()
end)
```
