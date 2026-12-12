//! Problem Details for HTTP APIs (RFC 7807): the one shape every framework-generated API error
//! uses, so clients parse a single format.
//!
//! ```json
//! {"type":"https://k-wrk.github.io/Orbita/problems/#not-found","title":"Not Found",
//!  "status":404,"detail":"No route matches GET /api/v1/nothing","instance":"/api/v1/nothing"}
//! ```
//!
//! `type` and `title` are stable per status code. `code` (when present) names the specific cause
//! machine-readably; other members are extensions.

use serde_json::{Map, Value, json};

/// Where the `type` URIs point: one documentation page with an anchor per status slug.
pub const TYPE_BASE: &str = "https://k-wrk.github.io/Orbita/problems/#";

pub const CONTENT_TYPE: &str = "application/problem+json; charset=utf-8";

/// Does this request expect a JSON error rather than a page or plain text?
///
/// An explicit `Accept` decides first (`application/problem+json` or `application/json` yes,
/// `text/html` no). Without a decisive `Accept` (curl, fetch defaults, `*/*`), a request under
/// `/api/` or one that sent a JSON body is treated as an API call.
pub fn wants_problem(path: &str, accept: Option<&str>, content_type: Option<&str>) -> bool {
    let accept = accept.unwrap_or("").to_ascii_lowercase();
    if accept.contains("application/problem+json") {
        return true;
    }
    if accept.contains("text/html") {
        return false;
    }
    if accept.contains("application/json") {
        return true;
    }
    let under_api = path == "/api" || path.starts_with("/api/");
    let json_body = content_type
        .map(|c| c.to_ascii_lowercase().contains("json"))
        .unwrap_or(false);
    under_api || json_body
}

/// `(slug, title)` for a status: `404` is `("not-found", "Not Found")`.
pub fn slug_and_title(status: u16) -> (String, String) {
    let title = hyper::StatusCode::from_u16(status)
        .ok()
        .and_then(|s| s.canonical_reason())
        .unwrap_or("Error")
        .to_string();
    let slug = title.to_ascii_lowercase().replace(' ', "-");
    (slug, title)
}

/// The problem document. `extras` are added as extension members (they never replace the five
/// standard ones).
pub fn body(
    status: u16,
    detail: Option<&str>,
    instance: Option<&str>,
    code: Option<&str>,
    extras: Map<String, Value>,
) -> Value {
    let (slug, title) = slug_and_title(status);
    let mut doc = Map::new();
    doc.insert("type".into(), json!(format!("{TYPE_BASE}{slug}")));
    doc.insert("title".into(), json!(title));
    doc.insert("status".into(), json!(status));
    if let Some(d) = detail.filter(|d| !d.is_empty()) {
        doc.insert("detail".into(), json!(d));
    }
    if let Some(i) = instance.filter(|i| !i.is_empty()) {
        doc.insert("instance".into(), json!(i));
    }
    if let Some(c) = code {
        doc.insert("code".into(), json!(c));
    }
    for (k, v) in extras {
        doc.entry(k).or_insert(v);
    }
    Value::Object(doc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_accept_decides_before_the_path() {
        assert!(wants_problem("/x", Some("application/json"), None));
        assert!(wants_problem("/x", Some("application/problem+json"), None));
        assert!(!wants_problem(
            "/api/v1/items",
            Some("text/html,application/xhtml+xml"),
            None
        ));
        // A browser-style Accept that lists html first stays html even though it also allows json.
        assert!(!wants_problem(
            "/x",
            Some("text/html, application/json;q=0.9"),
            None
        ));
    }

    #[test]
    fn without_a_decisive_accept_api_paths_and_json_bodies_count_as_api() {
        assert!(wants_problem("/api/v1/items", None, None));
        assert!(wants_problem("/api/v1/items", Some("*/*"), None));
        assert!(wants_problem("/api", None, None));
        assert!(wants_problem(
            "/orders",
            Some("*/*"),
            Some("application/json; charset=utf-8")
        ));
        assert!(!wants_problem("/about", Some("*/*"), None));
        assert!(!wants_problem("/apiary", None, None));
    }

    #[test]
    fn type_and_title_are_stable_per_status() {
        assert_eq!(
            slug_and_title(404),
            ("not-found".into(), "Not Found".into())
        );
        assert_eq!(slug_and_title(429).0, "too-many-requests");
        assert_eq!(slug_and_title(500).0, "internal-server-error");
        assert_eq!(slug_and_title(413).0, "payload-too-large");
        assert_eq!(slug_and_title(999), ("error".into(), "Error".into()));
    }

    #[test]
    fn the_body_has_the_standard_members_and_extensions_never_override_them() {
        let mut extras = Map::new();
        extras.insert("retry_after".into(), json!(60));
        extras.insert("status".into(), json!(1));
        let b = body(
            429,
            Some("slow down"),
            Some("/api/x"),
            Some("rate_limited"),
            extras,
        );
        assert_eq!(
            b["type"],
            "https://k-wrk.github.io/Orbita/problems/#too-many-requests"
        );
        assert_eq!(b["title"], "Too Many Requests");
        assert_eq!(b["status"], 429);
        assert_eq!(b["detail"], "slow down");
        assert_eq!(b["instance"], "/api/x");
        assert_eq!(b["code"], "rate_limited");
        assert_eq!(b["retry_after"], 60);
        let bare = body(404, None, None, None, Map::new());
        assert!(bare.get("detail").is_none() && bare.get("instance").is_none());
    }
}
