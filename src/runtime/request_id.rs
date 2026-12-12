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

/// A new id: 16 random hex characters for this process followed by a counter, 32 in all. It is
/// unique across processes (the random half) and cheap (no system call per request).
pub fn generate() -> String {
    static PROCESS: OnceLock<u64> = OnceLock::new();
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let process = *PROCESS.get_or_init(|| {
        let bytes = crate::runtime::stdlib::generate_random_bytes(8);
        bytes.iter().fold(0u64, |acc, b| (acc << 8) | u64::from(*b))
    });
    format!(
        "{process:016x}{:016x}",
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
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
            assert_eq!(id.len(), 32, "{bad:?} -> {id}");
        }
        assert_eq!(resolve(Some(&"a".repeat(129))).len(), 32);
        assert_eq!(resolve(Some(&"a".repeat(128))).len(), 128);
        assert_eq!(resolve(None).len(), 32);
    }

    #[test]
    fn generated_ids_are_unique() {
        let a = generate();
        let b = generate();
        assert_ne!(a, b);
        assert_eq!(a[..16], b[..16], "same process, same prefix");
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
