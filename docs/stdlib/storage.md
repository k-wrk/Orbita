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
