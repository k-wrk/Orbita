use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use hmac::{Hmac, Mac};
use mlua::{Function, Lua, LuaSerdeExt, Result as LuaResult, Table, Value};
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

tokio::task_local! {
    static TASK_CONTEXT: RefCell<BTreeMap<String, serde_json::Value>>;
}

static FALLBACK_CONTEXT: OnceLock<Mutex<BTreeMap<String, serde_json::Value>>> = OnceLock::new();

fn fallback_map() -> &'static Mutex<BTreeMap<String, serde_json::Value>> {
    FALLBACK_CONTEXT.get_or_init(|| Mutex::new(BTreeMap::new()))
}

/// Executa uma Future com um `ob:context` isolado para aquele request/job/workflow.
pub async fn with_task_context<F, T>(fut: F) -> T
where
    F: std::future::Future<Output = T>,
{
    TASK_CONTEXT
        .scope(RefCell::new(BTreeMap::new()), fut)
        .await
}

pub fn set_context_value(key: String, val: serde_json::Value) {
    let ok = TASK_CONTEXT
        .try_with(|cell| {
            cell.borrow_mut().insert(key.clone(), val.clone());
        })
        .is_ok();
    if !ok {
        if let Ok(mut guard) = fallback_map().lock() {
            guard.insert(key, val);
        }
    }
}

pub fn get_context_value(key: &str) -> Option<serde_json::Value> {
    if let Ok(val) = TASK_CONTEXT.try_with(|cell| cell.borrow().get(key).cloned()) {
        return val;
    }
    fallback_map()
        .lock()
        .ok()
        .and_then(|g| g.get(key).cloned())
}

pub fn forget_context_value(key: &str) {
    let ok = TASK_CONTEXT
        .try_with(|cell| {
            cell.borrow_mut().remove(key);
        })
        .is_ok();
    if !ok {
        if let Ok(mut guard) = fallback_map().lock() {
            guard.remove(key);
        }
    }
}

pub fn clear_context() {
    let ok = TASK_CONTEXT
        .try_with(|cell| {
            cell.borrow_mut().clear();
        })
        .is_ok();
    if !ok {
        if let Ok(mut guard) = fallback_map().lock() {
            guard.clear();
        }
    }
}

/// Snapshot do contexto atual (usado automaticamente pelo `ob:log`).
pub fn current_context_snapshot() -> BTreeMap<String, serde_json::Value> {
    if let Ok(map) = TASK_CONTEXT.try_with(|cell| cell.borrow().clone()) {
        return map;
    }
    fallback_map()
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default()
}

pub fn build_context_module(lua: &Lua) -> LuaResult<Table> {
    let t = lua.create_table()?;

    t.set(
        "add",
        lua.create_function(|_, (key, value): (String, Value)| {
            let json_val = serde_json::to_value(&value)
                .map_err(|e| mlua::Error::RuntimeError(format!("context.add: {e}")))?;
            set_context_value(key, json_val);
            Ok(())
        })?,
    )?;

    t.set(
        "get",
        lua.create_function(|lua, key: String| match get_context_value(&key) {
            Some(v) => lua.to_value(&v),
            None => Ok(Value::Nil),
        })?,
    )?;

    t.set(
        "has",
        lua.create_function(|_, key: String| Ok(get_context_value(&key).is_some()))?,
    )?;

    t.set(
        "forget",
        lua.create_function(|_, key: String| {
            forget_context_value(&key);
            Ok(())
        })?,
    )?;

    t.set(
        "clear",
        lua.create_function(|_, ()| {
            clear_context();
            Ok(())
        })?,
    )?;

    t.set(
        "all",
        lua.create_function(|lua, ()| {
            let snap = current_context_snapshot();
            let out = lua.create_table()?;
            for (k, v) in snap {
                out.set(k, lua.to_value(&v)?)?;
            }
            Ok(out)
        })?,
    )?;

    t.set(
        "scope",
        lua.create_async_function(|_, (initial, func): (Option<Table>, Function)| async move {
            let mut seed = BTreeMap::new();
            if let Some(tbl) = initial {
                for pair in tbl.pairs::<String, Value>() {
                    let (k, v) = pair?;
                    if let Ok(jv) = serde_json::to_value(&v) {
                        seed.insert(k, jv);
                    }
                }
            }
            TASK_CONTEXT
                .scope(RefCell::new(seed), async move {
                    func.call_async::<Value>(()).await
                })
                .await
        })?,
    )?;

    Ok(t)
}

// ============================================================================
// HMAC-SHA256 & Signed URLs (reutilizado por ob:router e ob:storage)
// ============================================================================

pub fn hmac_sha256(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

pub fn hmac_sha256_hex(key: &[u8], data: &[u8]) -> String {
    hex::encode(hmac_sha256(key, data))
}

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn parse_duration_secs(raw: &str) -> Result<u64, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err("empty duration".into());
    }
    if let Ok(n) = s.parse::<u64>() {
        return Ok(n);
    }
    let (num_part, unit) = s.split_at(s.len() - 1);
    let n: u64 = num_part
        .parse()
        .map_err(|_| format!("invalid duration '{raw}'"))?;
    match unit {
        "s" => Ok(n),
        "m" => Ok(n.saturating_mul(60)),
        "h" => Ok(n.saturating_mul(3600)),
        "d" => Ok(n.saturating_mul(86400)),
        _ => Err(format!("unknown duration unit in '{raw}' (use s/m/h/d)")),
    }
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Gera URL assinada com HMAC-SHA256 e parâmetro opcional `expires`.
/// Default lifetime of a signed URL when the caller does not specify one.
pub const DEFAULT_SIGNED_URL_TTL_SECS: u64 = 3600;

pub fn create_signed_url(
    path: &str,
    extra_query: &BTreeMap<String, String>,
    expires_in_secs: Option<u64>,
    secret: &str,
) -> String {
    let (base_path, existing_qs) = match path.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (path, None),
    };

    let mut params: BTreeMap<String, String> = BTreeMap::new();
    if let Some(qs) = existing_qs {
        for pair in qs.split('&').filter(|s| !s.is_empty()) {
            if let Some((k, v)) = pair.split_once('=') {
                params.insert(k.to_string(), v.to_string());
            } else {
                params.insert(pair.to_string(), String::new());
            }
        }
    }
    for (k, v) in extra_query {
        params.insert(k.clone(), v.clone());
    }
    // A signed URL without an expiry is a bearer token that never expires:
    // it leaks into proxy logs, browser history, `Referer` headers and
    // screenshots. A safe default is applied when the caller does not choose
    // one, so the URL is always time-limited.
    let ttl = expires_in_secs.unwrap_or(DEFAULT_SIGNED_URL_TTL_SECS);
    params.insert("expires".into(), (now_unix_secs() + ttl).to_string());

    let canonical_qs = params
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&");
    let to_sign = if canonical_qs.is_empty() {
        base_path.to_string()
    } else {
        format!("{base_path}?{canonical_qs}")
    };
    let sig = hmac_sha256_hex(secret.as_bytes(), to_sign.as_bytes());
    if canonical_qs.is_empty() {
        format!("{base_path}?signature={sig}")
    } else {
        format!("{base_path}?{canonical_qs}&signature={sig}")
    }
}

/// Valida uma URL assinada (path + query string) com verificação constant-time e checagem de expiração.
pub fn verify_signed_url(url_or_path: &str, secret: &str) -> bool {
    let (base_path, qs) = match url_or_path.split_once('?') {
        Some((p, q)) => (p, q),
        None => return false,
    };

    let mut params: BTreeMap<String, String> = BTreeMap::new();
    let mut provided_sig: Option<String> = None;
    for pair in qs.split('&').filter(|s| !s.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        if k == "signature" {
            provided_sig = Some(v.to_string());
        } else {
            params.insert(k.to_string(), v.to_string());
        }
    }

    let Some(sig) = provided_sig else {
        return false;
    };

    // An expiry is mandatory: a signature without one is a permanent bearer
    // token. `now >= exp` also closes the one-second window where the URL
    // would still be valid on the exact second it expired.
    let Some(exp_str) = params.get("expires") else {
        return false;
    };
    let Ok(exp) = exp_str.parse::<u64>() else {
        return false;
    };
    if now_unix_secs() >= exp {
        return false;
    }

    let canonical_qs = params
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&");
    let to_sign = if canonical_qs.is_empty() {
        base_path.to_string()
    } else {
        format!("{base_path}?{canonical_qs}")
    };
    let expected = hmac_sha256_hex(secret.as_bytes(), to_sign.as_bytes());
    constant_time_eq(sig.as_bytes(), expected.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_url_roundtrip_and_tamper_detection() {
        let mut q = BTreeMap::new();
        q.insert("invite".into(), "42".into());
        let url = create_signed_url("/accept", &q, Some(300), "super-secret");
        assert!(verify_signed_url(&url, "super-secret"));
        assert!(!verify_signed_url(&url, "wrong-secret"));
        assert!(!verify_signed_url(&url.replace("invite=42", "invite=43"), "super-secret"));
    }

    #[test]
    fn signed_url_without_an_expiry_is_refused() {
        // A signature with no `expires` is a permanent bearer token: it must
        // never be accepted.
        let mut q = BTreeMap::new();
        q.insert("invite".into(), "42".into());
        let without_expiry = create_signed_url("/accept", &q, None, "super-secret");
        assert!(
            without_expiry.contains("expires="),
            "a signed URL must always carry an expiry"
        );
        assert!(verify_signed_url(&without_expiry, "super-secret"));

        // A hand-crafted signature without `expires` is rejected even when
        // the HMAC is correct.
        let to_sign = "/accept?invite=42";
        let sig = hmac_sha256_hex(b"super-secret", to_sign.as_bytes());
        let forged = format!("/accept?invite=42&signature={sig}");
        assert!(!verify_signed_url(&forged, "super-secret"));
    }

    #[test]
    fn signed_url_expiry_is_enforced() {
        let mut q = BTreeMap::new();
        q.insert("invite".into(), "42".into());
        // A window of zero is already expired.
        let expired = create_signed_url("/accept", &q, Some(0), "super-secret");
        assert!(!verify_signed_url(&expired, "super-secret"));
    }

    #[test]
    fn parse_durations() {
        assert_eq!(parse_duration_secs("30s").unwrap(), 30);
        assert_eq!(parse_duration_secs("5m").unwrap(), 300);
        assert_eq!(parse_duration_secs("2h").unwrap(), 7200);
        assert_eq!(parse_duration_secs("3d").unwrap(), 259200);
    }
}
