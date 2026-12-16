# Deprecations

Anything scheduled for removal still works, prints a warning once per process, and names its
replacement:

```text
deprecated: <what> will be removed in 2.0, use <replacement>
```

Removal happens only in a major release, after at least one minor release of warnings. Set
`ORBITA_NO_DEPRECATIONS=1` to silence the warnings (for example in a CI log you are not ready to
clean up). TypeLua libraries can raise the same warning with `ob.deprecate(what, instead)`.

One item is deprecated right now (below). Four others were deprecated earlier (the `window_secs` rate-limit option,
the `expires_in` option of `jwt_sign`, the `loader` export of a route file and `ob_sha256$` password hashes) and were
removed before 1.0, as the compatibility policy allows for 0.x. What each of those does now is further down.

| Deprecated | Use instead | Since | Removed in |
| :--- | :--- | :--- | :--- |
| `ob init --agent-init` | `ob init --agent` | 0.9.20 | 2.0 |

## Removed in 0.9.17

Each of these now raises an error that names the replacement, so an application that still uses one
fails loudly instead of changing behaviour.

**`window_secs`** (`router.rate_limit`): use `window`, which takes seconds or a duration string:

```lua
router.rate_limit({ max = 100, window = "1m" })
```

**`expires_in`** (`jwt_sign` options): use `ttl`, seconds or a duration string:

```lua
local token = auth.jwt_sign({ sub = user.id }, nil, { ttl = "24h" })
```

**`loader`** (a route file's data function): rename it to `load`:

```lua
return {
    load = function(ctx)
        return { posts = Post:all() }
    end,
}
```

**`ob_sha256$` password hashes** no longer verify: `crypto.verify_password` returns `false` for them and
prints one line on stderr. They were iterated SHA-256 and fast to brute-force. Affected users must set a
new password (a reset e-mail, an admin action); `crypto.hash_password` writes Argon2id. `crypto.needs_rehash`
still returns `true` for any hash that is not Argon2.
