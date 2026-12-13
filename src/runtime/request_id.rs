//! Request ids and trace context.
//!
//! Every request gets an id. A client (or the proxy in front) may send `X-Request-Id` and the
//! same id is used, so one request can be followed from the proxy through the app and its logs;
//! otherwise Orbita makes one. The id is `ctx.request_id`, the `X-Request-Id` response header, a
//! field of every `ob:log` line written while the request runs, and the `request_id` member of
//! problem documents.
//!
//! A valid W3C `traceparent` header is not interpreted beyond its trace id: that is logged as
//! `trace_id`, so logs line up with the distributed trace the caller started.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

/// Longest client-supplied id accepted. Longer ones are replaced, not truncated.
const MAX_LEN: usize = 128;

/// Is `id` safe to echo into a header and a log line?
fn is_acceptable(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_LEN
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:/+=~".contains(&b))
}

/// Crockford's base32, the alphabet of a ULID (no `I`, `L`, `O` or `U`).
const CROCKFORD: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// The 26 characters of a ULID: 128 bits, 5 at a time from the top, the first one only 3.
fn encode_ulid(mut value: u128) -> String {
    let mut out = [b'0'; 26];
    for slot in out.iter_mut().rev() {
        *slot = CROCKFORD[(value & 31) as usize];
        value >>= 5;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A new id: a ULID. 48 bits of milliseconds since the epoch, so ids sort by time and a log reads in
/// order, then 80 bits that start random for this process and count up for each request. It is unique
/// across processes (the random start), always greater than the one before it in the same process, and
/// cheap (no system call per request).
pub fn generate() -> String {
    const RANDOM_BITS: u32 = 80;
    static START: OnceLock<u128> = OnceLock::new();
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    // 79 bits, so the count never wraps the 80 that are left.
    let start = *START.get_or_init(|| {
        let bytes = crate::runtime::stdlib::generate_random_bytes(10);
        let value = bytes
            .iter()
            .fold(0u128, |acc, b| (acc << 8) | u128::from(*b));
        value & ((1u128 << (RANDOM_BITS - 1)) - 1)
    });
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
        & ((1u128 << 48) - 1);
    let count = u128::from(COUNTER.fetch_add(1, Ordering::Relaxed));
    encode_ulid((millis << RANDOM_BITS) | (start + count))
}

/// The id to use for a request: the client's when acceptable, otherwise a new one.
pub fn resolve(supplied: Option<&str>) -> String {
    match supplied.map(str::trim) {
        Some(id) if is_acceptable(id) => id.to_string(),
        _ => generate(),
    }
}

/// The trace id of a W3C `traceparent` (`00-<32 hex>-<16 hex>-<2 hex>`), if it is well formed.
pub fn trace_id(traceparent: &str) -> Option<String> {
    let mut parts = traceparent.trim().split('-');
    let (version, trace, span, flags) =
        (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let hex = |s: &str, len: usize| s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit());
    let all_zero = |s: &str| s.bytes().all(|b| b == b'0');
    (hex(version, 2)
        && version != "ff"
        && hex(trace, 32)
        && !all_zero(trace)
        && hex(span, 16)
        && !all_zero(span)
        && hex(flags, 2))
    .then(|| trace.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reasonable_client_id_is_kept_and_anything_else_is_replaced() {
        assert_eq!(resolve(Some("req-1234.abc:x/y")), "req-1234.abc:x/y");
        assert_eq!(resolve(Some("  padded  ")), "padded");
        for bad in ["", "   ", "has space", "new\nline", "quo\"te", "<script>"] {
            let id = resolve(Some(bad));
            assert_ne!(id, bad.trim());
            assert_eq!(id.len(), 26, "{bad:?} -> {id}");
        }
        assert_eq!(resolve(Some(&"a".repeat(129))).len(), 26);
        assert_eq!(resolve(Some(&"a".repeat(128))).len(), 128);
        assert_eq!(resolve(None).len(), 26);
    }

    #[test]
    fn generated_ids_are_ulids_that_sort_in_the_order_they_were_made() {
        let ids: Vec<String> = (0..1000).map(|_| generate()).collect();
        for id in &ids {
            assert_eq!(id.len(), 26);
            assert!(id.bytes().all(|b| CROCKFORD.contains(&b)), "{id}");
            assert!(id.as_bytes()[0] <= b'7', "a ULID fits 128 bits: {id}");
        }
        assert!(ids.windows(2).all(|w| w[0] < w[1]), "strictly increasing");
    }

    #[test]
    fn the_ulid_alphabet_and_layout_match_the_spec() {
        assert_eq!(encode_ulid(0), "00000000000000000000000000");
        assert_eq!(encode_ulid(u128::MAX), "7ZZZZZZZZZZZZZZZZZZZZZZZZZ");
        assert_eq!(encode_ulid(31), "0000000000000000000000000Z");
        // The time is the first 10 characters: a later millisecond sorts after an earlier one.
        assert!(encode_ulid(2u128 << 80) > encode_ulid(1u128 << 80));
    }

    #[test]
    fn only_a_well_formed_traceparent_gives_a_trace_id() {
        let ok = "00-4BF92F3577B34DA6A3CE929D0E0E4736-00f067aa0ba902b7-01";
        assert_eq!(
            trace_id(ok).as_deref(),
            Some("4bf92f3577b34da6a3ce929d0e0e4736")
        );
        for bad in [
            "",
            "garbage",
            "00-short-00f067aa0ba902b7-01",
            "00-00000000000000000000000000000000-00f067aa0ba902b7-01",
            "00-4bf92f3577b34da6a3ce929d0e0e4736-0000000000000000-01",
            "ff-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
            "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7",
        ] {
            assert_eq!(trace_id(bad), None, "{bad}");
        }
    }
}
