//! Regression tests for audit findings that had no dedicated test (SECURITY_AUDIT.md §11.4).

use std::path::PathBuf;

use crate::runtime::{OrbRuntime, Permissions};

fn rt() -> OrbRuntime {
    OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new()).unwrap()
}

/// M-01: the documented `window = "1m"` is honoured, and `window_secs` stays an alias.
#[tokio::test]
async fn m01_rate_limit_window_option_is_read() {
    rt().eval_source(
        r#"
        local router = require("ob:router")
        for _, opts in ipairs({ { max = 1, window = "1m" }, { max = 1, window_secs = 60 } }) do
            local app = router.new()
                :use(router.rate_limit(opts))
                :get("/x", function(ctx) return ctx:text("ok") end)
            local req = { method = "GET", path = "/x", remote_addr = "10.9.9.9", query = {} }
            assert(app:handle(req).status == 200)
            assert(app:handle(req).status == 429, "limit not applied for " .. tostring(opts.window or opts.window_secs))
        end
    "#,
        "@m01",
    )
    .await
    .unwrap();
}

/// M-11: CORS sends `Vary: Origin` and can be scoped to a path prefix.
#[tokio::test]
async fn m11_cors_vary_and_path_prefix() {
    rt().eval_source(
        r#"
        local router = require("ob:router")
        local app = router.new()
            :use(router.cors({ origin = "https://a.test", path_prefix = "/api" }))
            :get("/api/x", function(ctx) return ctx:text("ok") end)
            :get("/page", function(ctx) return ctx:text("ok") end)
        local api = app:handle({ method = "GET", path = "/api/x", query = {} })
        assert(api.headers["Access-Control-Allow-Origin"] == "https://a.test")
        assert(api.headers["Vary"] == "Origin")
        local page = app:handle({ method = "GET", path = "/page", query = {} })
        assert(page.headers["Access-Control-Allow-Origin"] == nil, "CORS leaked outside the prefix")
    "#,
        "@m11",
    )
    .await
    .unwrap();
}

/// M-08: legacy password hashes are flagged for a transparent re-hash.
#[tokio::test]
async fn m08_legacy_hashes_need_rehash() {
    rt().eval_source(
        r#"
        local crypto = require("ob:crypto")
        assert(crypto.needs_rehash("ob_sha256$1000$abcd$ef01") == true)
        local fresh = crypto.hash_password("s3cret")
        assert(crypto.needs_rehash(fresh) == false)
        assert(crypto.verify_password("s3cret", fresh) == true)
        assert(crypto.verify_password("wrong", fresh) == false)
    "#,
        "@m08",
    )
    .await
    .unwrap();
}

/// M-15: a non-scalar column default is rejected instead of being written into SQL.
#[tokio::test]
async fn m15_non_scalar_default_is_rejected() {
    rt().eval_source(
        r#"
        local db = require("ob:db")
        assert(pcall(function() return db.text():default("ok") end))
        assert(pcall(function() return db.integer():default(3) end))
        local ok = pcall(function() return db.text():default({ "x" }) end)
        assert(not ok, "a table default must be refused")
    "#,
        "@m15",
    )
    .await
    .unwrap();
}

/// M-10: the web scaffold registers `security_headers()` and `rate_limit()`.
#[test]
fn m10_web_scaffold_enables_security_headers() {
    let dir = std::env::temp_dir().join(format!("ob-m10-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let files = crate::generator::init_web_project(&dir, Some("demo".into())).unwrap();
    let all: String = files
        .iter()
        .filter_map(|f| std::fs::read_to_string(f).ok())
        .collect();
    assert!(
        all.contains("security_headers()"),
        "scaffold lacks security_headers"
    );
    assert!(all.contains("rate_limit("), "scaffold lacks rate_limit");
    let _ = std::fs::remove_dir_all(&dir);
}

/// M-03: raw `{{{ }}}` interpolation is reported by the linter.
#[test]
fn m03_linter_flags_raw_interpolation() {
    let diags = crate::fmt_lint::lint_source("page.html", "<p>{{{ user_input }}}</p>\n");
    assert!(
        diags
            .iter()
            .any(|d| d.code == "W001" && d.message.contains("raw"))
    );
    let clean = crate::fmt_lint::lint_source("page.html", "<p>{{ user_input }}</p>\n");
    assert!(!clean.iter().any(|d| d.message.contains("raw")));
}

/// M-04: the comparison used for CSRF tokens and signatures is exact and length-aware.
#[test]
fn m04_constant_time_eq_is_exact() {
    use crate::runtime::context::constant_time_eq;
    assert!(constant_time_eq(b"abc", b"abc"));
    assert!(!constant_time_eq(b"abc", b"abd"));
    assert!(!constant_time_eq(b"abc", b"abcd"));
    assert!(!constant_time_eq(b"", b"a"));
    assert!(constant_time_eq(b"", b""));
}

/// M-07: a custom S3 endpoint must use https, and object keys cannot traverse.
#[test]
fn m07_s3_endpoint_requires_https() {
    use crate::runtime::storage::{s3_presigned_url_for_tests, sanitize_key_for_tests};
    assert!(s3_presigned_url_for_tests(Some("http://minio.local:9000")).is_err());
    assert!(s3_presigned_url_for_tests(Some("https://minio.local:9000")).is_ok());
    assert!(sanitize_key_for_tests("a/../b").is_err());
    assert!(sanitize_key_for_tests("a/b.txt").is_ok());
}

/// M-06: `http.fetch` refuses loopback, private and metadata destinations before connecting.
#[tokio::test]
async fn m06_fetch_refuses_internal_destinations() {
    let rt = OrbRuntime::new(
        PathBuf::from("."),
        crate::permissions::Permissions::allow_all(),
        None,
        Vec::new(),
    )
    .unwrap();
    rt.eval_source(
        r#"
        local http = require("ob:http")
        for _, url in ipairs({
            "http://127.0.0.1:9/", "http://localhost:9/", "http://169.254.169.254/latest/meta-data/",
            "http://10.0.0.1/", "http://[::1]:9/",
        }) do
            local ok, err = pcall(http.fetch, url)
            assert(not ok, url .. " was not refused")
            assert(tostring(err):lower():find("not allowed") or tostring(err):lower():find("blocked")
                or tostring(err):lower():find("refus") or tostring(err):lower():find("private"),
                "unexpected error for " .. url .. ": " .. tostring(err))
        end
    "#,
        "@m06",
    )
    .await
    .unwrap();
}
