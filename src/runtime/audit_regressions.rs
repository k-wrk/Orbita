//! Regression tests for audit findings that had no dedicated test.

use std::path::PathBuf;

use crate::runtime::{OrbRuntime, Permissions};

fn rt() -> OrbRuntime {
    OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new()).unwrap()
}

/// M-01: the documented `window = "1m"` is honoured; the old `window_secs` is an error since 0.9.17.
#[tokio::test]
async fn m01_rate_limit_window_option_is_read() {
    rt().eval_source(
        r#"
        local router = require("ob:router")
        for _, opts in ipairs({ { max = 1, window = "1m" }, { max = 1, window = 60 } }) do
            local app = router.new()
                :use(router.rate_limit(opts))
                :get("/x", function(ctx) return ctx:text("ok") end)
            local req = { method = "GET", path = "/x", remote_addr = "10.9.9.9", query = {} }
            assert(app:handle(req).status == 200)
            assert(app:handle(req).status == 429, "limit not applied for " .. tostring(opts.window))
        end
    "#,
        "@m01",
    )
    .await
    .unwrap();
}

/// The window really sets `Retry-After`, and the removed `window_secs` is an error that names `window`.
#[tokio::test]
async fn rate_limit_window_sets_the_window_and_window_secs_is_an_error() {
    rt().eval_source(
        r#"
        local router = require("ob:router")
        for _, case in ipairs({ { { max = 1, window = 7 }, "7" }, { { max = 1, window = "9s" }, "9" } }) do
            local app = router.new()
                :use(router.rate_limit(case[1]))
                :get("/x", function(ctx) return ctx:text("ok") end)
            local req = { method = "GET", path = "/x", remote_addr = "10.9.9.8", query = {} }
            assert(app:handle(req).status == 200)
            local res = app:handle(req)
            assert(res.status == 429)
            assert(res.headers["Retry-After"] == case[2], "Retry-After was " .. tostring(res.headers["Retry-After"]))
        end
        local ok, err = pcall(router.rate_limit, { max = 1, window_secs = 7 })
        assert(not ok and tostring(err):find("window_secs", 1, true) and tostring(err):find("`window`", 1, true), tostring(err))
    "#,
        "@window_alias",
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

/// M-08: legacy `ob_sha256$` hashes are flagged for re-hash and, since 0.9.17, never verify.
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
        assert(crypto.verify_password("pw", "ob_sha256$1000$abcd$ef01") == false)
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

/// `allow_private = true` reaches a loopback service on purpose, refuses other schemes and does not
/// follow a redirect; without it the same URL is refused.
#[tokio::test]
async fn fetch_allow_private_reaches_loopback_and_never_follows_redirects() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 1024];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]).into_owned();
                let reply = if head.starts_with("GET /go ") {
                    "HTTP/1.1 302 Found\r\nLocation: http://169.254.169.254/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                } else {
                    "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"
                };
                let _ = sock.write_all(reply.as_bytes()).await;
            });
        }
    });
    let rt = OrbRuntime::new(
        PathBuf::from("."),
        crate::permissions::Permissions::allow_all(),
        None,
        Vec::new(),
    )
    .unwrap();
    rt.eval_source(
        &format!(
            r#"
        local http = require("ob:http")
        local base = "http://127.0.0.1:{port}"
        local refused = pcall(http.fetch, base .. "/")
        assert(not refused, "loopback was reachable without allow_private")
        local res = http.fetch(base .. "/", {{ allow_private = true }})
        assert(res.status == 200 and res.body == "ok", tostring(res.status))
        local moved = http.fetch(base .. "/go", {{ allow_private = true }})
        assert(moved.status == 302, "a redirect was followed: " .. tostring(moved.status))
        local bad = pcall(http.fetch, "ftp://127.0.0.1/", {{ allow_private = true }})
        assert(not bad, "a non-http scheme was accepted")
    "#
        ),
        "@allow_private",
    )
    .await
    .unwrap();
}

fn prod_runtime(tag: &str) -> (OrbRuntime, PathBuf) {
    let d = std::env::temp_dir().join(format!("ob-prod-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("config.toml"), "[app]\nenv = \"production\"\n").unwrap();
    let rt = OrbRuntime::new(d.clone(), Permissions::default(), None, Vec::new()).unwrap();
    (rt, d)
}

/// C-02 / C-03: in production a 500 never leaks a stack trace and the profiler is hidden.
#[tokio::test]
async fn c02_c03_production_hides_traces_and_profiler() {
    let (rt, dir) = prod_runtime("c02");
    rt.eval_source(
        r#"
        local router = require("ob:router")
        local app = router.new()
            :get("/boom", function(ctx) error("secret internal detail /srv/app/secret.lua") end)
        local r = app:handle({ method = "GET", path = "/boom", query = {} })
        assert(r.status == 500)
        local body = tostring(r.body or "")
        assert(not body:find("secret internal detail"), "error text leaked: " .. body)
        assert(not body:find("stack traceback"), "stack trace leaked")
        assert(not body:find("/srv/app"), "path leaked")
        local dbg = app:handle({ method = "GET", path = "/__orbita/debug", query = {} })
        assert(dbg.status == 404, "profiler reachable in production: " .. tostring(dbg.status))
        local nf = app:handle({ method = "GET", path = "/nope", query = {} })
        assert(nf.status == 404)
    "#,
        "@c02",
    )
    .await
    .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// Route params, query strings and JSON responses survive the dispatch pipeline.
#[tokio::test]
async fn dispatch_params_query_and_json() {
    rt().eval_source(
        r#"
        local router = require("ob:router")
        local app = router.new()
            :get("/users/[id]", function(ctx)
                return ctx:json({ id = ctx.params.id, q = ctx.query.q })
            end)
            :post("/echo", function(ctx) return ctx:text("posted") end)
        local r = app:handle({ method = "GET", path = "/users/42", query = { q = "x" } })
        assert(r.status == 200)
        assert(tostring(r.body):find('"id":"42"') or tostring(r.body):find('"id": "42"'))
        assert(tostring(r.headers["Content-Type"]):find("application/json"))
        assert(app:handle({ method = "DELETE", path = "/users/42", query = {} }).status == 405
            or app:handle({ method = "DELETE", path = "/users/42", query = {} }).status == 404)
        local redirect = router.new():get("/a", function(ctx) return ctx:redirect("/b") end)
        local rr = redirect:handle({ method = "GET", path = "/a", query = {} })
        assert(rr.status == 302 and rr.headers["Location"] == "/b")
    "#,
        "@dispatch",
    )
    .await
    .unwrap();
}

#[cfg(test)]
mod deprecation_regressions {
    use crate::runtime::{OrbRuntime, Permissions};
    use std::path::PathBuf;

    #[tokio::test]
    async fn jwt_sign_honours_a_duration_string_and_rejects_a_bad_ttl() {
        let rt =
            OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new()).unwrap();
        rt.eval_source(
            r#"
            local auth = require("ob:auth")
            local secret = "0123456789abcdef0123456789abcdef"
            local function claims(opts)
                local token = auth.jwt_sign({ sub = "1" }, secret, opts)
                local payload, err = auth.jwt_verify(token, secret)
                assert(payload, err)
                return payload
            end

            -- The documented form: a duration string. It used to be dropped, issuing a token
            -- with no `exp` that never expired.
            local day = claims({ ttl = "24h" })
            assert(day.exp, "ttl = \"24h\" produced a token without exp")
            assert(day.exp - day.iat == 86400, "wrong lifetime: " .. tostring(day.exp - day.iat))
            assert(claims({ ttl = 90 }).exp - claims({ ttl = 90 }).iat == 90)
            assert(claims({ ttl = "15m" }).exp - claims({ ttl = "15m" }).iat == 900)
            -- the old alias was removed in 0.9.17: an error that names `ttl`
            local gone, gone_err = pcall(auth.jwt_sign, { sub = "1" }, secret, { expires_in = 60 })
            assert(not gone and tostring(gone_err):find("ttl", 1, true), tostring(gone_err))
            -- no option: no expiry, as before
            assert(claims(nil).exp == nil)

            -- A value that cannot be read is an error, not a token that lives forever.
            local ok = pcall(auth.jwt_sign, { sub = "1" }, secret, { ttl = "soon" })
            assert(not ok, "a bad ttl was accepted")
            assert(not pcall(auth.jwt_sign, { sub = "1" }, secret, { ttl = -5 }))
            assert(not pcall(auth.jwt_sign, { sub = "1" }, secret, { ttl = true }))
        "#,
            "@jwt_ttl",
        )
        .await
        .unwrap();
    }

    #[test]
    fn a_route_file_exports_load_and_the_old_loader_name_is_an_error() {
        use crate::runtime::router::route_load_fn_for_tests as route_load_fn;
        let lua = mlua::Lua::new();
        let load: mlua::Table = lua.load("return { load = function() end }").eval().unwrap();
        let old: mlua::Table = lua
            .load("return { loader = function() end }")
            .eval()
            .unwrap();
        let none: mlua::Table = lua.load("return { page = function() end }").eval().unwrap();
        assert!(route_load_fn(&load).unwrap().is_some());
        let err = route_load_fn(&old).unwrap_err().to_string();
        assert!(err.contains("loader") && err.contains("`load`"), "{err}");
        assert!(route_load_fn(&none).unwrap().is_none());
    }
}

#[tokio::test]
async fn v099_security_regressions() {
    let dir = std::env::temp_dir().join(format!("orbita-v099-sec-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let pub_dir = dir.join("public");
    std::fs::create_dir_all(&pub_dir).unwrap();
    std::fs::write(dir.join(".env"), "APP_SECRET=topsecret").unwrap();
    #[cfg(unix)]
    let _ = std::os::unix::fs::symlink(dir.join(".env"), pub_dir.join("leak.txt"));

    let rt = OrbRuntime::new(dir.clone(), Permissions::default(), None, Vec::new()).unwrap();
    rt.eval_source(
        r#"
        local router = require("ob:router")

        -- 1. Empty CORS origins fails closed (must not emit '*').
        local cors_app = router.new()
            :use(router.cors({ origins = {} }))
            :get("/x", function(ctx) return ctx:text("ok") end)
        local cr = cors_app:handle({
            method = "GET",
            path = "/x",
            headers = { origin = "https://evil.com" },
        })
        assert(cr.headers["Access-Control-Allow-Origin"] == nil, "empty origins fell back to *")

        -- 2. Open redirect same_origin requires a host delimiter.
        local redir_app = router.new():get("/r", function(ctx)
            local ok = pcall(function() return ctx:redirect("https://example.com.evil.com/p") end)
            return ctx:text(ok and "allowed" or "blocked")
        end)
        local rr = redir_app:handle({
            method = "GET",
            path = "/r",
            headers = { host = "example.com" },
        })
        assert(rr.body == "blocked", "subdomain prefix bypassed redirect same_origin")

        -- 3. Non-ASCII Authorization header must not panic in CSRF middleware.
        local csrf_app = router.new()
            :use(router.csrf())
            :post("/p", function(ctx) return ctx:text("ok") end)
        local cresp = csrf_app:handle({
            method = "POST",
            path = "/p",
            headers = { authorization = "\xEF\xBF\xBD\xEF\xBF\xBD\xEF\xBF\xBD" },
        })
        assert(cresp.status == 403, "expected 403 for invalid CSRF with non-ASCII auth")

        -- 4. Static symlink pointing outside the mounted dir (to ../.env) is refused.
        local static_app = router.new():static("/public", "public")
        local sr = static_app:handle({ method = "GET", path = "/public/leak.txt" })
        assert(sr.status == 404, "symlink inside public/ escaped to ../.env")
    "#,
        "@v099_regressions",
    )
    .await
    .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn v099_pg_tls_from_url_regression() {
    use crate::runtime::db::pg_tls::SslMode;

    // Password containing `&sslmode=disable` without `?` must not downgrade TLS.
    assert_eq!(
        SslMode::from_url("postgres://u:pass&sslmode=disable@db.example.com/app"),
        SslMode::Prefer
    );
}
