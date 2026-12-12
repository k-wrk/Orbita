use super::*;

// ============================================================================
// orb:crypto
// ============================================================================

pub(super) fn build_crypto_module(lua: &Lua) -> LuaResult<Table> {
    let t = lua.create_table()?;

    t.set(
        "sha256",
        lua.create_function(|_, data: mlua::String| {
            let mut hasher = Sha256::new();
            hasher.update(data.as_bytes());
            Ok(hex::encode(hasher.finalize()))
        })?,
    )?;

    t.set(
        "hex_encode",
        lua.create_function(|_, data: mlua::String| Ok(hex::encode(data.as_bytes())))?,
    )?;

    t.set(
        "random_hex",
        lua.create_function(|_, len: Option<usize>| {
            let n = len.unwrap_or(32).clamp(1, 256);
            let bytes = generate_random_bytes(n);
            Ok(hex::encode(bytes))
        })?,
    )?;

    t.set(
        "hash_password",
        lua.create_function(|_, password: String| {
            let salt_bytes = generate_random_bytes(16);
            let salt = SaltString::encode_b64(&salt_bytes).map_err(|e| {
                mlua::Error::RuntimeError(format!("crypto.hash_password salt: {e}"))
            })?;
            let hash = Argon2::default()
                .hash_password(password.as_bytes(), &salt)
                .map_err(|e| mlua::Error::RuntimeError(format!("crypto.hash_password: {e}")))?;
            Ok(hash.to_string())
        })?,
    )?;

    // Whether a stored hash should be upgraded.
    //
    // Legacy `ob_sha256$…` hashes are iterated SHA-256: fast to brute-force on
    // a GPU. They are still accepted for verification (removing them would
    // lock out every existing user), but applications should re-hash the
    // password on the next successful login:
    //
    //     if crypto.verify_password(pw, user.password_hash) then
    //         if crypto.needs_rehash(user.password_hash) then
    //             user.password_hash = crypto.hash_password(pw)
    //             user:save()
    //         end
    //     end
    t.set(
        "needs_rehash",
        lua.create_function(|_, stored: String| {
            Ok(!stored.starts_with("$argon2id$") && !stored.starts_with("$argon2i$"))
        })?,
    )?;

    t.set(
        "verify_password",
        lua.create_function(|_, (password, stored): (String, String)| {
            // Argon2id default (PHC format `$argon2id$...`)
            if stored.starts_with("$argon2") {
                let Ok(parsed) = PasswordHash::new(&stored) else {
                    return Ok(false);
                };
                return Ok(Argon2::default()
                    .verify_password(password.as_bytes(), &parsed)
                    .is_ok());
            }

            // Backward compatibility with legacy hashes `ob_sha256$...`
            if stored.starts_with("ob_sha256$") {
                crate::deprecation::warn_known("password hashes in the legacy `ob_sha256$` format");
            }
            let parts: Vec<&str> = stored.split('$').collect();
            if parts.len() != 4 || parts[0] != "ob_sha256" {
                return Ok(false);
            }
            let Ok(rounds) = parts[1].parse::<u32>() else {
                return Ok(false);
            };
            let Ok(salt) = hex::decode(parts[2]) else {
                return Ok(false);
            };
            let Ok(expected) = hex::decode(parts[3]) else {
                return Ok(false);
            };
            let actual = derive_password_hash(password.as_bytes(), &salt, rounds);
            if actual.len() != expected.len() {
                return Ok(false);
            }
            let mut diff = 0u8;
            for (a, b) in actual.iter().zip(expected.iter()) {
                diff |= a ^ b;
            }
            Ok(diff == 0)
        })?,
    )?;

    Ok(t)
}

pub(crate) fn generate_random_bytes(len: usize) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::io::Read;
        if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
            let mut buf = vec![0u8; len];
            if f.read_exact(&mut buf).is_ok() {
                return buf;
            }
        }
    }
    // Cross-platform fallback using RandomState + SystemTime + SHA-256
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    use std::time::{SystemTime, UNIX_EPOCH};

    let mut out = Vec::with_capacity(len);
    let mut counter = 0u64;
    while out.len() < len {
        let mut h = RandomState::new().build_hasher();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        h.write_u128(nanos);
        h.write_u64(counter);
        let seed = h.finish().to_le_bytes();
        let mut sha = Sha256::new();
        sha.update(seed);
        sha.update(counter.to_le_bytes());
        out.extend_from_slice(&sha.finalize());
        counter += 1;
    }
    out.truncate(len);
    out
}

pub(super) fn derive_password_hash(password: &[u8], salt: &[u8], rounds: u32) -> [u8; 32] {
    let mut digest = [0u8; 32];
    let mut h = Sha256::new();
    h.update(salt);
    h.update(password);
    digest.copy_from_slice(&h.finalize());
    for _ in 1..rounds {
        let mut r = Sha256::new();
        r.update(digest);
        r.update(salt);
        r.update(password);
        digest.copy_from_slice(&r.finalize());
    }
    digest
}
