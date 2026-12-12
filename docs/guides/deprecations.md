# Deprecations

Anything scheduled for removal still works, prints a warning once per process, and names its
replacement:

```text
deprecated: router.rate_limit option `window_secs` will be removed in 2.0, use `window` (for example `window = "1m"`)
```

Removal happens only in a major release, after at least one minor release of warnings. Set
`ORBITA_NO_DEPRECATIONS=1` to silence the warnings (for example in a CI log you are not ready to
clean up). TypeLua libraries can raise the same warning with `ob.deprecate(what, instead)`.

Nothing is removed before 2.0, and every item below is deprecated, not broken.

| Deprecated | Use instead | Since | Removed in |
| :--- | :--- | :--- | :--- |
| `router.rate_limit` option `window_secs` | `window` (for example `window = "1m"`) | 0.8.0 | 2.0 |
| `ob:auth` `jwt_sign` option `expires_in` | `ttl` (for example `{ ttl = "24h" }`) | 0.9.0 | 2.0 |
| The `loader` export of a route file | `load` | 0.9.0 | 2.0 |
| Password hashes in the legacy `ob_sha256$` format | `crypto.hash_password` (Argon2id) | 0.9.0 | 2.0 |

## Migrating

**`window_secs`** is the old name of the rate-limit window. It is read as seconds; `window` also
takes a duration string:

```lua
router.rate_limit({ max = 100, window = "1m" })
```

**`expires_in`** in `jwt_sign` options was an undocumented alias. `ttl` takes seconds or a duration
string:

```lua
local token = auth.jwt_sign({ sub = user.id }, nil, { ttl = "24h" })
```

**`loader`** is the old name of the function that loads a page's data. Rename it:

```lua
return {
    load = function(ctx)
        return { posts = Post:all() }
    end,
}
```

**Legacy password hashes** keep verifying, so nobody is locked out, but they are iterated SHA-256
and fast to brute-force. Upgrade each one on the user's next successful login:

```lua
if crypto.verify_password(password, user.password_hash) then
    if crypto.needs_rehash(user.password_hash) then
        user.password_hash = crypto.hash_password(password)
        user:save()
    end
end
```

See [Versioning policy](../index.md) for what is frozen at 1.0.
