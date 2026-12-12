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

/// One deprecated item: what it is, what replaces it, and when it was deprecated.
pub struct Item {
    pub what: &'static str,
    pub instead: &'static str,
    pub since: &'static str,
}

/// Every deprecated item in the runtime. `docs/guides/deprecations.md` lists the same items (a
/// test keeps the two in step), and each one warns through [`warn_known`].
pub const ITEMS: &[Item] = &[
    Item {
        what: "router.rate_limit option `window_secs`",
        instead: "`window` (for example `window = \"1m\"`)",
        since: "0.8.0",
    },
    Item {
        what: "ob:auth jwt_sign option `expires_in`",
        instead: "`ttl` (for example `{ ttl = \"24h\" }`)",
        since: "0.9.0",
    },
    Item {
        what: "the `loader` export of a route file",
        instead: "`load`",
        since: "0.9.0",
    },
    Item {
        what: "password hashes in the legacy `ob_sha256$` format",
        instead: "`crypto.hash_password` (Argon2id); re-hash on login when `crypto.needs_rehash(stored)` is true",
        since: "0.9.0",
    },
];

/// Warns about a registered item by its `what`. An unknown name is a bug in the caller.
pub fn warn_known(what: &str) -> bool {
    match ITEMS.iter().find(|i| i.what == what) {
        Some(i) => warn(i.what, i.instead),
        None => {
            debug_assert!(false, "unregistered deprecation: {what}");
            false
        }
    }
}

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
    fn every_registered_item_is_listed_in_the_deprecations_guide() {
        let guide = include_str!("../docs/guides/deprecations.md");
        for item in ITEMS {
            // The table cell holds the item as written in the registry, without the backticks
            // that would be doubled inside a code span.
            let first_word = item.what.split('`').nth(1).unwrap_or(item.what);
            assert!(
                guide.contains(first_word),
                "docs/guides/deprecations.md does not mention {:?}",
                item.what
            );
            assert!(guide.contains(item.since), "{} has no since", item.what);
        }
        assert_eq!(
            guide.matches("\n| ").count().saturating_sub(2),
            ITEMS.len(),
            "the guide's table and ITEMS list a different number of items"
        );
    }

    #[test]
    fn every_item_names_a_replacement_and_a_version() {
        for item in ITEMS {
            assert!(
                !item.instead.is_empty() && item.since.contains('.'),
                "{}",
                item.what
            );
        }
    }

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
