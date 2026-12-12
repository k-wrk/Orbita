//! Deprecation warnings: one place that says "this still works, but stop using it".
//!
//! A warning is printed to stderr **once per process** for each deprecated item, in the form
//! `deprecated: <what> will be removed in <version>, use <instead>`. Set `ORBITA_NO_DEPRECATIONS=1`
//! to silence them (for example in a CI log you are not ready to clean up).
//!
//! Rust code calls [`warn`]; TypeLua libraries call `ob.deprecate(what, instead [, removed_in])`.

use std::collections::HashSet;
use std::sync::Mutex;

/// The release in which deprecated features are removed unless a call says otherwise.
pub const DEFAULT_REMOVED_IN: &str = "2.0";

static SEEN: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// The warning text, without printing it.
pub fn message(what: &str, removed_in: &str, instead: &str) -> String {
    format!("deprecated: {what} will be removed in {removed_in}, use {instead}")
}

/// Records `what` as warned about. Returns `true` the first time, `false` afterwards.
fn first_time(what: &str) -> bool {
    let mut guard = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    guard
        .get_or_insert_with(HashSet::new)
        .insert(what.to_string())
}

fn silenced() -> bool {
    std::env::var("ORBITA_NO_DEPRECATIONS")
        .map(|v| !v.is_empty() && v != "0")
        .unwrap_or(false)
}

/// Warns that `what` is deprecated, removed in `removed_in`, replaced by `instead`.
/// Prints at most once per `what`; returns whether it printed.
pub fn warn_in(what: &str, removed_in: &str, instead: &str) -> bool {
    if !first_time(what) || silenced() {
        return false;
    }
    eprintln!("{}", message(what, removed_in, instead));
    true
}

/// [`warn_in`] with the default removal version ([`DEFAULT_REMOVED_IN`]).
pub fn warn(what: &str, instead: &str) -> bool {
    warn_in(what, DEFAULT_REMOVED_IN, instead)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_message_names_what_when_and_instead() {
        assert_eq!(
            message("rate_limit option `window_secs`", "2.0", "`window`"),
            "deprecated: rate_limit option `window_secs` will be removed in 2.0, use `window`"
        );
    }

    #[test]
    fn each_item_is_reported_once() {
        assert!(warn("unit-test-item-a", "b"));
        assert!(!warn("unit-test-item-a", "b"));
        assert!(!warn_in("unit-test-item-a", "3.0", "c"));
        assert!(warn("unit-test-item-b", "b"));
    }
}
