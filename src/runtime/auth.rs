use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use hmac::{Hmac, Mac};
use mlua::{Function, Lua, LuaSerdeExt, RegistryKey, Result as LuaResult, Table, Value};
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

/// The lifetime requested in `jwt_sign`'s options: `ttl` (seconds or a duration such as `"24h"`).
///
/// A value that is present but cannot be read is an **error**: it used to be dropped, which issued
/// a token with no `exp` that never expired, despite the documented `{ ttl = "24h" }`.
/// `expires_in` (the old, undocumented name) was removed in 0.9.17 and is an error.
fn jwt_ttl(opts: &Table) -> LuaResult<Option<u64>> {
    if !matches!(opts.get::<Value>("expires_in")?, Value::Nil) {
        return Err(mlua::Error::RuntimeError(
            "ob:auth jwt_sign: `expires_in` was removed in 0.9.17, use `ttl` (for example `{ ttl = \"24h\" }`)".into(),
        ));
    }
    let (key, value) = match opts.get::<Value>("ttl")? {
        Value::Nil => return Ok(None),
        v => ("ttl", v),
    };
    match value {
        Value::Integer(n) if n > 0 => Ok(Some(n as u64)),
        Value::Number(n) if n > 0.0 && n.is_finite() => Ok(Some(n as u64)),
        Value::String(s) => crate::runtime::context::parse_duration_secs(&s.to_str()?)
            .map(Some)
            .map_err(|e| mlua::Error::RuntimeError(format!("ob:auth jwt_sign: bad `{key}`: {e}"))),
        _ => Err(mlua::Error::RuntimeError(format!(
            "ob:auth jwt_sign: `{key}` must be a positive number of seconds or a duration string such as \"24h\""
        ))),
    }
}

/// Resolves the HMAC secret used to sign JWTs, session cookies and signed URLs.
///
/// Order of precedence:
///   1. an explicit secret passed by the caller;
///   2. `APP_SECRET` / `[app].secret` from the resolved configuration;
///   3. in production: an error — a signing secret is mandatory;
///   4. otherwise: a per-installation secret generated at random and stored in
///      `storage/.app_secret`.
///
/// Step 4 replaces the old hard-coded `"orbita-dev-secret-change-in-production"`
/// constant. That constant was public in the repository, so anyone could forge
/// a session cookie or an `role = "admin"` JWT for any deployment that did not
/// explicitly set `APP_SECRET`.
fn resolve_secret(explicit: Option<String>) -> LuaResult<String> {
    if let Some(s) = explicit
        && !s.is_empty()
    {
        return Ok(s);
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    if let Some(cached) = cached_secret(&cwd) {
        return Ok(cached);
    }
    let secret = resolve_configured_secret(&cwd)?;
    remember_secret(&cwd, &secret);
    Ok(secret)
}

/// The secrets resolved from the configuration, by project directory. Signing and verifying run on every
/// authenticated request, and resolving reads `config.toml` and `.env` each time. Not kept in unit tests, which change
/// the environment inside one process; `--watch` clears it when it restarts the app.
#[cfg(not(test))]
static SECRETS: std::sync::Mutex<Vec<(std::path::PathBuf, String)>> =
    std::sync::Mutex::new(Vec::new());

#[cfg(not(test))]
fn cached_secret(cwd: &std::path::Path) -> Option<String> {
    let guard = SECRETS.lock().unwrap_or_else(|e| e.into_inner());
    guard.iter().find(|(d, _)| d == cwd).map(|(_, s)| s.clone())
}

#[cfg(not(test))]
fn remember_secret(cwd: &std::path::Path, secret: &str) {
    SECRETS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((cwd.to_path_buf(), secret.to_string()));
}

#[cfg(not(test))]
pub fn forget_secrets() {
    SECRETS.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

#[cfg(test)]
fn cached_secret(_: &std::path::Path) -> Option<String> {
    None
}

#[cfg(test)]
fn remember_secret(_: &std::path::Path, _: &str) {}

#[cfg(test)]
pub fn forget_secrets() {}

fn resolve_configured_secret(cwd: &std::path::Path) -> LuaResult<String> {
    let cfg = crate::config::AppConfig::load(cwd);
    if !cfg.app.secret.is_empty() {
        return Ok(cfg.app.secret);
    }
    if cfg.is_prod() {
        return Err(mlua::Error::RuntimeError(
            "ob:auth: APP_SECRET (env or [app].secret in config.local.toml) is required in production"
                .into(),
        ));
    }
    Ok(local_dev_secret(cwd))
}

/// Loads the per-installation development secret, generating it on first use.
///
/// The secret is persisted so sessions survive restarts, but it is random and
/// never leaves the machine. When it cannot be persisted (read-only project
/// directory), an ephemeral secret is used for this process only.
fn local_dev_secret(project_dir: &std::path::Path) -> String {
    let path = project_dir.join("storage").join(".app_secret");

    if let Ok(existing) = std::fs::read_to_string(&path) {
        let trimmed = existing.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }

    let secret = hex::encode(crate::runtime::stdlib::generate_random_bytes(32));

    if let Some(parent) = path.parent()
        && std::fs::create_dir_all(parent).is_ok()
    {
        // Restrict to the owner: the file is a signing key.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::write(&path, &secret);
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        #[cfg(not(unix))]
        {
            let _ = std::fs::write(&path, &secret);
        }
        eprintln!(
            "ob:auth: generated a development signing secret at {} — set APP_SECRET for a stable one across machines.",
            path.display()
        );
    } else {
        eprintln!(
            "ob:auth: could not persist a development signing secret; using an ephemeral one (sessions will not survive a restart)."
        );
    }

    secret
}

fn b64url_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity((data.len() * 4).div_ceil(3));
    let mut i = 0;
    while i + 3 <= data.len() {
        let n = ((data[i] as u32) << 16) | ((data[i + 1] as u32) << 8) | (data[i + 2] as u32);
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(TABLE[((n >> 6) & 63) as usize] as char);
        out.push(TABLE[(n & 63) as usize] as char);
        i += 3;
    }
    let rem = data.len() - i;
    if rem == 1 {
        let n = (data[i] as u32) << 16;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
    } else if rem == 2 {
        let n = ((data[i] as u32) << 16) | ((data[i + 1] as u32) << 8);
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(TABLE[((n >> 6) & 63) as usize] as char);
    }
    out
}

fn b64url_decode(input: &str) -> Option<Vec<u8>> {
    let mut buf = Vec::with_capacity(input.len() * 3 / 4);
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    for b in input.bytes() {
        if b == b'=' {
            break;
        }
        let val = match b {
            b'A'..=b'Z' => (b - b'A') as u32,
            b'a'..=b'z' => (b - b'a' + 26) as u32,
            b'0'..=b'9' => (b - b'0' + 52) as u32,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | val;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            buf.push(((acc >> bits) & 0xff) as u8);
        }
    }
    Some(buf)
}

fn hmac_sign(secret: &str, msg: &[u8]) -> Vec<u8> {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key size");
    mac.update(msg);
    mac.finalize().into_bytes().to_vec()
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn sign_cookie_value(val: &str, secret: &str) -> String {
    let sig = hex::encode(hmac_sign(secret, val.as_bytes()));
    format!("{val}.{sig}")
}

pub fn verify_cookie_value(signed: &str, secret: &str) -> Option<String> {
    let (val, sig_hex) = signed.rsplit_once('.')?;
    let expected = hex::encode(hmac_sign(secret, val.as_bytes()));
    if constant_time_eq(sig_hex.as_bytes(), expected.as_bytes()) {
        Some(val.to_string())
    } else {
        None
    }
}

pub fn jwt_sign_hs256(
    mut payload: serde_json::Map<String, serde_json::Value>,
    secret: &str,
    ttl_secs: Option<u64>,
) -> LuaResult<String> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    payload
        .entry("iat".to_string())
        .or_insert_with(|| serde_json::json!(now));
    if let Some(ttl) = ttl_secs {
        payload.insert("exp".to_string(), serde_json::json!(now + ttl));
    }
    let header_b64 = b64url_encode(br#"{"alg":"HS256","typ":"JWT"}"#);
    let payload_bytes = serde_json::to_vec(&serde_json::Value::Object(payload))
        .map_err(|e| mlua::Error::RuntimeError(format!("ob:auth jwt encode: {e}")))?;
    let payload_b64 = b64url_encode(&payload_bytes);
    let signing_input = format!("{header_b64}.{payload_b64}");
    let sig_b64 = b64url_encode(&hmac_sign(secret, signing_input.as_bytes()));
    Ok(format!("{signing_input}.{sig_b64}"))
}

pub fn jwt_verify_hs256(token: &str, secret: &str) -> Result<serde_json::Value, String> {
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 3 {
        return Err("malformed JWT".to_string());
    }
    let signing_input = format!("{}.{}", parts[0], parts[1]);
    let expected_sig = b64url_encode(&hmac_sign(secret, signing_input.as_bytes()));
    if !constant_time_eq(parts[2].as_bytes(), expected_sig.as_bytes()) {
        return Err("invalid JWT signature".to_string());
    }
    let payload_bytes = b64url_decode(parts[1]).ok_or_else(|| "invalid JWT base64".to_string())?;
    let payload: serde_json::Value =
        serde_json::from_slice(&payload_bytes).map_err(|e| format!("invalid JWT json: {e}"))?;

    if let Some(exp) = payload.get("exp").and_then(|v| v.as_u64()) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        if now >= exp {
            return Err("JWT expired".to_string());
        }
    }
    Ok(payload)
}

/// Builds `require("ob:auth")`: JWT (HS256), signed cookie helpers, and Laravel/Symfony-style Policies/Gates.
/// Production needs a configured signing secret of at least 32 characters, and it is checked
/// **when `ob:auth` is loaded**, which for an app is at boot, instead of at the first login.
///
/// An app that never loads `ob:auth` needs no secret. `ob routes` only lists routes, so it is
/// exempt. A secret passed explicitly in code (`jwt_sign(payload, "...")`) bypasses this check;
/// `ob lint` warns about it.
const MIN_SECRET_LEN: usize = 32;

fn check_production_secret() -> LuaResult<()> {
    if crate::runtime::router::dump_mode() {
        return Ok(());
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let cfg = crate::config::AppConfig::load(&cwd);
    if !cfg.is_prod() || cfg.app.secret.chars().count() >= MIN_SECRET_LEN {
        return Ok(());
    }
    let state = if cfg.app.secret.is_empty() {
        "is not set"
    } else {
        "is shorter than 32 characters"
    };
    Err(mlua::Error::RuntimeError(format!(
        "ob:auth: in production APP_SECRET (or [app].secret in config.local.toml) {state}. \
         Tokens and sessions are signed with it, so it must be at least {MIN_SECRET_LEN} random characters. \
         Generate one with `openssl rand -hex 32` and set it in the environment."
    )))
}

pub fn build_auth_module(lua: &Lua) -> LuaResult<Table> {
    check_production_secret()?;
    let t = lua.create_table()?;
    let gates: Arc<Mutex<HashMap<String, RegistryKey>>> = Arc::new(Mutex::new(HashMap::new()));

    // auth.jwt_sign(payload, secret?, opts?) -> token
    t.set(
        "jwt_sign",
        lua.create_function(
            |lua, (payload, secret, opts): (Table, Option<String>, Option<Table>)| {
                let sec = resolve_secret(secret)?;
                let ttl = match &opts {
                    Some(o) => jwt_ttl(o)?,
                    None => None,
                };
                let json_val: serde_json::Value = lua.from_value(Value::Table(payload))?;
                let map = match json_val {
                    serde_json::Value::Object(m) => m,
                    _ => {
                        return Err(mlua::Error::RuntimeError(
                            "ob:auth jwt_sign payload must be a table".into(),
                        ));
                    }
                };
                jwt_sign_hs256(map, &sec, ttl)
            },
        )?,
    )?;

    // auth.jwt_verify(token, secret?) -> (payload, nil) | (nil, err)
    t.set(
        "jwt_verify",
        lua.create_function(|lua, (token, secret): (String, Option<String>)| {
            let sec = resolve_secret(secret)?;
            match jwt_verify_hs256(&token, &sec) {
                Ok(val) => Ok((lua.to_value(&val)?, Value::Nil)),
                Err(reason) => Ok((Value::Nil, Value::String(lua.create_string(&reason)?))),
            }
        })?,
    )?;

    // auth.sign_value(value, secret?) -> signed_str
    t.set(
        "sign_value",
        lua.create_function(|_, (value, secret): (String, Option<String>)| {
            let sec = resolve_secret(secret)?;
            Ok(sign_cookie_value(&value, &sec))
        })?,
    )?;

    // auth.verify_value(signed, secret?) -> value | nil
    t.set(
        "verify_value",
        lua.create_function(|_, (signed, secret): (String, Option<String>)| {
            let sec = resolve_secret(secret)?;
            Ok(verify_cookie_value(&signed, &sec))
        })?,
    )?;

    // auth.define(ability, fn(user, resource)) — Laravel Gate / Symfony Voter
    let gates_def = gates.clone();
    t.set(
        "define",
        lua.create_function(move |lua, (ability, handler): (String, Function)| {
            let key = lua.create_registry_value(handler)?;
            gates_def.lock().unwrap().insert(ability, key);
            Ok(true)
        })?,
    )?;

    // auth.can(user, ability, resource?) -> boolean
    let gates_can = gates.clone();
    t.set(
        "can",
        lua.create_function(
            move |lua, (user, ability, resource): (Value, String, Option<Value>)| {
                let func = {
                    let guard = gates_can.lock().unwrap();
                    match guard.get(&ability) {
                        Some(k) => lua.registry_value::<Function>(k)?,
                        None => return Ok(false),
                    }
                };
                let allowed: Value = func.call((user, resource.unwrap_or(Value::Nil)))?;
                Ok(matches!(allowed, Value::Boolean(true)))
            },
        )?,
    )?;

    // auth.authorize(user, ability, resource?) -> true or error("403 Forbidden: ...")
    let gates_auth = gates;
    t.set(
        "authorize",
        lua.create_function(
            move |lua, (user, ability, resource): (Value, String, Option<Value>)| {
                let func = {
                    let guard = gates_auth.lock().unwrap();
                    match guard.get(&ability) {
                        Some(k) => lua.registry_value::<Function>(k)?,
                        None => {
                            return Err(mlua::Error::RuntimeError(format!(
                                "403 Forbidden: undefined policy '{ability}'"
                            )));
                        }
                    }
                };
                let allowed: Value = func.call((user, resource.unwrap_or(Value::Nil)))?;
                if matches!(allowed, Value::Boolean(true)) {
                    Ok(true)
                } else {
                    Err(mlua::Error::RuntimeError(format!(
                        "403 Forbidden: unauthorized for '{ability}'"
                    )))
                }
            },
        )?,
    )?;

    Ok(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jwt_and_signed_cookies_roundtrip_and_reject_tampering() {
        let mut payload = serde_json::Map::new();
        payload.insert("sub".into(), serde_json::json!(42));
        payload.insert("role".into(), serde_json::json!("admin"));

        let token = jwt_sign_hs256(payload, "s3cr3t", Some(3600)).unwrap();
        let verified = jwt_verify_hs256(&token, "s3cr3t").unwrap();
        assert_eq!(verified["sub"], 42);
        assert_eq!(verified["role"], "admin");

        assert!(jwt_verify_hs256(&token, "wrong-secret").is_err());

        let signed = sign_cookie_value("session-abc", "cookie-key");
        assert_eq!(
            verify_cookie_value(&signed, "cookie-key").as_deref(),
            Some("session-abc")
        );
        assert!(verify_cookie_value(&format!("{signed}x"), "cookie-key").is_none());
    }
}
