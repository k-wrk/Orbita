# SQLite, JSON & Cryptography (`ob:sqlite`, `ob:json`, `ob:crypto`)

## Introduction

These three core modules power persistence, data interchange, and security across every Orbita application — all implemented in compiled Rust with zero external system libraries.

---

## `ob:json` — Fast JSON Serialization

Powered by Rust's `serde_json`, `ob:json` encodes and decodes nested TypeLua tables at native speed:

```lua
local json = require("ob:json")

-- Compact JSON (ideal for HTTP APIs & logs)
local compact = json.encode({
    id     = 42,
    title  = "Ship Orbita",
    tags   = { "rust", "typelua" },
    active = true,
})

-- Pretty-printed JSON (ideal for CLI output & config snapshots)
local pretty = json.encode_pretty({ status = "ok", count = 3 })

-- Safe decoding with pcall for untrusted payloads
local ok, data = pcall(json.decode, compact)
if not ok then
    print("Invalid JSON:", data)
else
    print(data.title, data.tags[1]) --> "Ship Orbita", "rust"
end
```

---

## `ob:crypto` — Hashing, Tokens & Argon2id Passwords

`ob:crypto` provides modern, constant-time cryptographic primitives without pulling in OpenSSL:

| Function | Returns | Best Used For |
| :--- | :--- | :--- |
| `crypto.hash_password(plain)` | PHC `$argon2id$...` string | Storing user passwords securely (unique random salt per hash) |
| `crypto.verify_password(plain, hash)` | `boolean` | Constant-time password verification on login |
| `crypto.random_hex(bytes?)` | Hex string (default 32 bytes → 64 chars) | API keys, session IDs, reset tokens, CSRF secrets |
| `crypto.sha256(str)` | 64-char lowercase hex digest | Webhook verification, content hashing, ETags |
| `crypto.hex_encode(str)` | Hex-encoded string | Encoding binary strings safely |

```lua
local crypto = require("ob:crypto")

-- Password registration & login
local hash = crypto.hash_password("correct-horse-battery-staple")
assert(crypto.verify_password("correct-horse-battery-staple", hash) == true)
assert(crypto.verify_password("wrong-password", hash) == false)

-- Generating a cryptographically secure API key
local api_key = "ob_live_" .. crypto.random_hex(24)
local key_hash = crypto.sha256(api_key) -- store only the SHA-256 hash in the DB!
```

!!! tip "Store API Key Hashes, Never Plaintext Keys"
    Show `api_key` to the user **once** at creation time, and persist only `crypto.sha256(api_key)` in your database. On incoming API requests, hash the incoming header and compare hashes.

---

## `ob:sqlite` — Low-Level Bundled SQLite

For application models and multi-driver portability (SQLite + PostgreSQL + MySQL), prefer **[`ob:db`](db.md)**. When you want direct, minimal access to SQLite (for example, in a standalone CLI tool or embedded analytics script), use `ob:sqlite`:

- **Statically bundled** (`rusqlite`) — zero `libsqlite3` installation required.
- **Auto-tuned for disk files**: enables `WAL` mode, `busy_timeout = 5000`, `prepare_cached`, and a read-only reader pool automatically.

```lua
local sqlite = require("ob:sqlite")

local db = sqlite.open(":memory:") -- or sqlite.open("storage/local.db")
db:exec([[
    CREATE TABLE events (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        kind TEXT NOT NULL,
        created_at TEXT DEFAULT (datetime('now'))
    )
]])

db:exec("INSERT INTO events (kind) VALUES (?)", { "deploy.completed" })

local rows = db:query("SELECT id, kind, created_at FROM events ORDER BY id DESC")
for _, row in ipairs(rows) do
    print(`#{row.id}: {row.kind} ({row.created_at})`)
end

db:close()
```
