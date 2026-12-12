//! Router side of RFC 7807 error responses (see `crate::runtime::problem`).

use super::*;
use crate::runtime::problem;

/// Does the request in `ctx` expect a problem+json error?
pub(super) fn ctx_wants_problem(ctx: &Table) -> bool {
    let path = ctx.get::<String>("path").unwrap_or_default();
    let header = |name: &str| {
        ctx.get::<Table>("headers")
            .ok()
            .and_then(|h| h.get::<String>(name).ok())
    };
    problem::wants_problem(
        &path,
        header("accept").as_deref(),
        header("content-type").as_deref(),
    )
}

/// Adds the request id as the `request_id` extension member, unless the caller already set one.
pub(super) fn add_request_id(ctx: &Table, extras: &mut serde_json::Map<String, serde_json::Value>) {
    if let Ok(id) = ctx.raw_get::<String>("request_id") {
        extras
            .entry("request_id")
            .or_insert(serde_json::Value::String(id));
    }
}

/// A problem+json response for `status`.
pub(super) fn build_problem_response(
    lua: &Lua,
    ctx: &Table,
    status: u16,
    detail: Option<&str>,
    code: Option<&str>,
    extras: serde_json::Map<String, serde_json::Value>,
) -> LuaResult<Value> {
    let path = ctx.get::<String>("path").unwrap_or_default();
    let mut extras = extras;
    add_request_id(ctx, &mut extras);
    let doc = problem::body(status, detail, Some(&path), code, extras);
    build_text_response(lua, &doc.to_string(), status, problem::CONTENT_TYPE)
}

/// The framework's own error responses go through here: a problem document when the caller is an
/// API client, otherwise `fallback` (the plain text or page the framework always sent).
pub(super) fn error_response(
    lua: &Lua,
    ctx: &Table,
    status: u16,
    detail: Option<&str>,
    code: Option<&str>,
    fallback: impl FnOnce() -> LuaResult<Value>,
) -> LuaResult<Value> {
    if ctx_wants_problem(ctx) {
        build_problem_response(lua, ctx, status, detail, code, serde_json::Map::new())
    } else {
        fallback()
    }
}
