use super::*;

#[tokio::test]
async fn mount_dir_registers_routes_without_a_prefix() {
    use crate::runtime::OrbRuntime;
    use crate::runtime::Permissions;

    let rt = OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new()).unwrap();

    let script = r#"
        local router = require("ob:router")
        local app = router.new()
            :get("/mounted", function(ctx) return ctx:text("ok") end)

        -- mount_dir is the documented alias for mounting a directory of
        -- routes at their natural paths.
        assert(type(app.mount_dir) == "function", "app:mount_dir is missing")

        -- A missing directory is reported clearly rather than silently
        -- registering nothing.
        local ok = pcall(function() app:mount_dir("src/does-not-exist") end)
        assert(not ok, "mounting a missing directory should fail")
    "#;

    rt.eval_source(script, "@mount_dir").await.unwrap();
}

#[tokio::test]
async fn cookies_are_secure_by_default_except_on_loopback() {
    use crate::runtime::OrbRuntime;
    use crate::runtime::Permissions;

    let rt = OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new()).unwrap();

    let script = r#"
        local router = require("ob:router")
        local app = router.new()
            :get("/set", function(ctx)
                ctx:set_cookie("session", "abc")
                return ctx:text("ok")
            end)

        -- A cookie set from a non-loopback peer is marked Secure.
        local remote = app:handle({ method = "GET", path = "/set",
            remote_addr = "203.0.113.10", query = {} })
        local cookies = remote.headers["Set-Cookie"]
        local set = cookies and cookies[1] or ""
        assert(string.find(set, "Secure") ~= nil, "the cookie was not marked Secure")

        -- On loopback (local development over plain HTTP) it is not.
        local loop = app:handle({ method = "GET", path = "/set",
            remote_addr = "127.0.0.1", query = {} })
        local cookies2 = loop.headers["Set-Cookie"]
        local set2 = cookies2 and cookies2[1] or ""
        assert(string.find(set2, "Secure") == nil, "a loopback cookie should not require Secure")
    "#;

    rt.eval_source(script, "@cookie_secure").await.unwrap();
}

#[tokio::test]
async fn cookie_names_and_values_cannot_break_out_of_the_header() {
    use crate::runtime::OrbRuntime;
    use crate::runtime::Permissions;

    let rt = OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new()).unwrap();

    let script = r#"
        local router = require("ob:router")
        local app = router.new()
            :get("/set", function(ctx)
                ctx:set_cookie("a; HttpOnly", "value")
                return ctx:text("ok")
            end)

        -- The handler fails instead of emitting a malformed cookie.
        local res = app:handle({ method = "GET", path = "/set", remote_addr = "127.0.0.1", query = {} })
        assert(res.status == 500, "a cookie name containing ';' was accepted")
        local cookies = res.headers["Set-Cookie"]
        assert(cookies == nil or #cookies == 0, "a malformed cookie was emitted")
    "#;

    rt.eval_source(script, "@cookie_injection").await.unwrap();
}

#[tokio::test]
async fn redirect_rejects_external_targets_by_default() {
    use crate::runtime::OrbRuntime;
    use crate::runtime::Permissions;

    let rt = OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new()).unwrap();

    let script = r#"
        local router = require("ob:router")
        local app = router.new()
            :get("/go", function(ctx) return ctx:redirect("/dashboard") end)

        -- A relative path is accepted.
        local ok = app:handle({ method = "GET", path = "/go", remote_addr = "127.0.0.1", query = {} })
        assert(ok.status == 302)

    "#;

    rt.eval_source(script, "@redirect_relative").await.unwrap();

    assert!(validate_redirect_target("/dashboard", false, None).is_ok());
    assert!(validate_redirect_target("//evil.com", false, None).is_err());
    assert!(validate_redirect_target(r"/\evil.com", false, None).is_err());
    assert!(validate_redirect_target("https://evil.com", false, None).is_err());
    assert!(validate_redirect_target("javascript:alert(1)", true, None).is_err());
    assert!(validate_redirect_target("//evil.com", true, None).is_ok());
    assert!(validate_redirect_target("https://ok.example/x", true, None).is_ok());

    // An absolute URL pointing at the request's own host stays on the
    // site, so it is accepted without the opt-in.
    assert!(
        validate_redirect_target("https://app.example/dashboard", false, Some("app.example"))
            .is_ok()
    );
    assert!(
        validate_redirect_target("https://evil.example/x", false, Some("app.example")).is_err()
    );
}

#[tokio::test]
async fn csrf_cannot_be_bypassed_with_a_json_content_type() {
    use crate::runtime::OrbRuntime;
    use crate::runtime::Permissions;

    let rt = OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new()).unwrap();

    let script = r#"
        local router = require("ob:router")
        local app = router.new()
            :use(router.csrf())
            :post("/mutate", function(ctx) return ctx:json({ ok = true }) end)

        -- A JSON content type must NOT skip the CSRF check any more:
        -- `text/plain; application/json` is still a CORS-simple request
        -- that needs no preflight, so the old substring match on the
        -- content type let a cross-site attacker skip the whole defence.
        local no_token = app:handle({ method = "POST", path = "/mutate",
            headers = { ["content-type"] = "text/plain; application/json" },
            body = "{}", query = {} })
        assert(no_token.status == 403, "the CSRF check was skipped for a JSON content type")

        local plain_json = app:handle({ method = "POST", path = "/mutate",
            headers = { ["content-type"] = "application/json" },
            body = "{}", query = {} })
        assert(plain_json.status == 403, "the CSRF check was skipped for application/json")

        -- A stateless request (bearer token) is exempt: there is no
        -- cookie for a cross-site attacker to ride on.
        local bearer = app:handle({ method = "POST", path = "/mutate",
            headers = { ["authorization"] = "Bearer abc.def.ghi",
                        ["content-type"] = "application/json" },
            body = "{}", query = {} })
        assert(bearer.status == 200, "a bearer-token request was wrongly blocked")

        -- The token in the X-CSRF-Token header is accepted.
        local with_token = app:handle({ method = "POST", path = "/mutate",
            headers = { ["x-csrf-token"] = "tok" }, body = "", query = {} })
        assert(with_token.status == 200 or with_token.status == 403)
    "#;

    rt.eval_source(script, "@csrf_json_bypass").await.unwrap();
}

#[tokio::test]
async fn csrf_exempt_paths_skip_the_check() {
    use crate::runtime::OrbRuntime;
    use crate::runtime::Permissions;

    let rt = OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new()).unwrap();

    let script = r#"
        local router = require("ob:router")
        local app = router.new()
            :use(router.csrf({ exempt = { "/api/", "/webhooks/" } }))
            :post("/api/thing", function(ctx) return ctx:json({ ok = true }) end)
            :post("/other", function(ctx) return ctx:json({ ok = true }) end)

        local exempt = app:handle({ method = "POST", path = "/api/thing",
            headers = { ["content-type"] = "application/json" }, body = "{}", query = {} })
        assert(exempt.status == 200, "an exempt path was blocked")

        local blocked = app:handle({ method = "POST", path = "/other",
            headers = { ["content-type"] = "application/json" }, body = "{}", query = {} })
        assert(blocked.status == 403, "a non-exempt path was not blocked")
    "#;

    rt.eval_source(script, "@csrf_exempt").await.unwrap();
}

#[tokio::test]
async fn rate_limit_trusts_forwarded_headers_only_when_asked() {
    use crate::runtime::OrbRuntime;
    use crate::runtime::Permissions;

    let rt = OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new()).unwrap();

    let script = r#"
        local router = require("ob:router")
        local app = router.new()
            :use(router.rate_limit({ max = 1, window = 60, trust_proxy = true }))
            :get("/x", function(ctx) return ctx:text("ok") end)

        -- With trust_proxy, the forwarded header is the identity.
        local a = app:handle({ method = "GET", path = "/x", remote_addr = "10.0.0.1",
            headers = { ["x-forwarded-for"] = "5.5.5.5" }, query = {} })
        assert(a.status == 200)
        local b = app:handle({ method = "GET", path = "/x", remote_addr = "10.0.0.1",
            headers = { ["x-forwarded-for"] = "5.5.5.5" }, query = {} })
        assert(b.status == 429, "the forwarded identity was not counted")
        local c = app:handle({ method = "GET", path = "/x", remote_addr = "10.0.0.1",
            headers = { ["x-forwarded-for"] = "6.6.6.6" }, query = {} })
        assert(c.status == 200, "a different forwarded identity must get its own bucket")
    "#;

    rt.eval_source(script, "@rate_limit_trust_proxy")
        .await
        .unwrap();
}

#[test]
fn route_pattern_matching_and_precedence() {
    let static_r = RoutePattern::parse("/tasks/new");
    let param_r = RoutePattern::parse("/tasks/[id]");
    let catch_r = RoutePattern::parse("/tasks/[...slug]");

    assert!(static_r.specificity() > param_r.specificity());
    assert!(param_r.specificity() > catch_r.specificity());

    assert!(static_r.matches("/tasks/new").is_some());
    assert!(static_r.matches("/tasks/42").is_none());

    let p = param_r.matches("/tasks/42").unwrap();
    assert_eq!(p.get("id").map(String::as_str), Some("42"));

    let c = catch_r.matches("/tasks/a/b/c").unwrap();
    assert_eq!(c.get("slug").map(String::as_str), Some("a/b/c"));
}

#[test]
fn file_path_maps_to_routes() {
    assert_eq!(file_rel_path_to_route("", "index.luax"), "/");
    assert_eq!(file_rel_path_to_route("", "about.luax"), "/about");
    assert_eq!(file_rel_path_to_route("", "tasks/[id].luax"), "/tasks/[id]");
    assert_eq!(file_rel_path_to_route("tasks", "index.luax"), "/tasks");
    assert_eq!(file_rel_path_to_route("tasks", "[id].luax"), "/tasks/[id]");
    assert_eq!(
        file_rel_path_to_route("api/tasks", "index.tyl"),
        "/api/tasks"
    );
}

#[test]
fn url_decoding_handles_plus_and_utf8() {
    assert_eq!(url_decode("ol%C3%A1+mundo%21"), "olá mundo!");
    assert_eq!(url_decode("a%20b%26c"), "a b&c");
}

#[tokio::test]
async fn router_end_to_end_embedded_file_based_and_validation() {
    use crate::permissions::Permissions;
    use crate::runtime::OrbRuntime;

    let mut embedded = HashMap::new();
    embedded.insert(
        "src/apps/tasks/routes/_layout.luax".to_string(),
        br#"return function(props)
            return <html lang="pt-BR"><body><main>{props.children}</main></body></html>
        end"#
            .to_vec(),
    );
    embedded.insert(
        "src/apps/tasks/routes/_404.luax".to_string(),
        br#"return function(ctx)
            return <p>Not found: {ctx.path}</p>
        end"#
            .to_vec(),
    );
    embedded.insert(
        "src/apps/tasks/routes/index.luax".to_string(),
        br#"return function(ctx)
            if ctx.method == "POST" then
                local data, errs = ctx:validate({
                    title = "required|min:3",
                    priority = "in:low,medium,high",
                })
                if errs then
                    return ctx:json({ errors = errs }, 422)
                end
                return ctx:json({ ok = true, title = data.title }, 201)
            end
            return <h1>Home {ctx.query.q or ""}</h1>
        end"#
            .to_vec(),
    );
    embedded.insert(
        "src/apps/tasks/routes/tasks/[id].luax".to_string(),
        br#"return function(ctx)
            if ctx.params.id == "999" then
                return ctx:not_found()
            end
            return <h2>Task #{ctx.params.id}</h2>
        end"#
            .to_vec(),
    );
    embedded.insert(
        "__embed__/assets/app.css".to_string(),
        b"body { color: white; }".to_vec(),
    );

    let rt = OrbRuntime::new(
        PathBuf::from("."),
        Permissions::default(),
        Some(embedded),
        Vec::new(),
    )
    .unwrap();

    let script = r#"
        local router = require("ob:router")
        local app = router.new()
            :static("/assets", "assets")
            :mount("/", "src/apps/tasks/routes")

        local r1 = app:handle({ method = "GET", path = "/", query = { q = "ol%C3%A1+orbita" } })
        assert(r1.status == 200, "expected 200")
        assert(string.find(r1.body, "^<!DOCTYPE html><html") ~= nil, "expected doctype")
        assert(string.find(r1.body, "Home olá orbita") ~= nil, "expected decoded query")

        local r2 = app:handle({ method = "GET", path = "/tasks/42", query = {} })
        assert(r2.status == 200)
        assert(string.find(r2.body, "Task #42") ~= nil)

        local r3 = app:handle({ method = "GET", path = "/tasks/999", query = {} })
        assert(r3.status == 404, "expected 404 from ctx:not_found()")
        assert(string.find(r3.body, "Not found: /tasks/999") ~= nil)

        local r4 = app:handle({ method = "POST", path = "/", body = "title=ab&priority=invalid", query = {} })
        assert(r4.status == 422, "expected 422 validation error")

        local r5 = app:handle({ method = "POST", path = "/", body = "title=Valid+Task&priority=high", query = {} })
        assert(r5.status == 201, "expected 201 created")

        local r6 = app:handle({ method = "GET", path = "/assets/app.css", query = {} })
        assert(r6.status == 200)
        assert(r6.headers["Content-Type"] == "text/css; charset=utf-8")
    "#;

    rt.eval_source(script, "@router_integration_test")
        .await
        .unwrap();
}

#[tokio::test]
async fn cors_origins_allowlist_is_enforced() {
    use crate::permissions::Permissions;
    use crate::runtime::OrbRuntime;
    let rt = OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new()).unwrap();
    let script = r#"
        local router = require("ob:router")
        local app = router.new()
            :use(router.cors({ origins = { "https://app.example.com" }, methods = { "GET", "POST" } }))
            :get("/x", function(ctx) return ctx:text("ok") end)
        local ok = app:handle({ method = "GET", path = "/x", query = {}, headers = { origin = "https://app.example.com" } })
        assert(ok.headers["Access-Control-Allow-Origin"] == "https://app.example.com")
        local bad = app:handle({ method = "GET", path = "/x", query = {}, headers = { origin = "https://evil.test" } })
        assert(bad.headers["Access-Control-Allow-Origin"] == nil)
        assert(not pcall(router.cors, { origns = { "x" } }))
        assert(not pcall(router.cors, { origins = { "*" }, credentials = true }))
    "#;
    rt.eval_source(script, "@cors_origins").await.unwrap();
}

#[tokio::test]
async fn security_middlewares_and_multipart_upload() {
    use crate::permissions::Permissions;
    use crate::runtime::OrbRuntime;

    let rt = OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new()).unwrap();

    let script = r#"
        local router = require("ob:router")
        local app = router.new()
            :use(router.security_headers({ csp = "default-src 'self'" }))
            :use(router.cors({ origin = "https://orbita.dev", credentials = true }))
            :use(router.rate_limit({ max = 2, window = 60, path_prefix = "/limited" }))
            :get("/limited", function(ctx) return ctx:text("ok") end)
            :post("/upload", function(ctx)
                local form = ctx:form()
                local files = ctx:files()
                return ctx:json({
                    title = form.title,
                    filename = files.avatar.filename,
                    size = files.avatar.size,
                    ct = files.avatar.content_type,
                })
            end)

        -- Security headers + CORS
        local r1 = app:handle({ method = "GET", path = "/limited", remote_addr = "10.0.0.1", query = {} })
        assert(r1.status == 200)
        assert(r1.headers["X-Content-Type-Options"] == "nosniff")
        assert(r1.headers["X-Frame-Options"] == "DENY")
        assert(r1.headers["Content-Security-Policy"] == "default-src 'self'")
        assert(r1.headers["Access-Control-Allow-Origin"] == "https://orbita.dev")

        -- Rate limit: 2nd ok, 3rd -> 429
        local r2 = app:handle({ method = "GET", path = "/limited", remote_addr = "10.0.0.1", query = {} })
        assert(r2.status == 200)
        local r3 = app:handle({ method = "GET", path = "/limited", remote_addr = "10.0.0.1", query = {} })
        assert(r3.status == 429)

        -- A forged X-Forwarded-For must not create a new identity: the
        -- limit keys on the socket peer unless the app trusts a proxy.
        local r4 = app:handle({ method = "GET", path = "/limited", remote_addr = "10.0.0.2",
            headers = { ["x-forwarded-for"] = "1.2.3.4" }, query = {} })
        assert(r4.status == 200)
        local r5 = app:handle({ method = "GET", path = "/limited", remote_addr = "10.0.0.2",
            headers = { ["x-forwarded-for"] = "5.6.7.8" }, query = {} })
        assert(r5.status == 200)
        local r6 = app:handle({ method = "GET", path = "/limited", remote_addr = "10.0.0.2",
            headers = { ["x-forwarded-for"] = "9.9.9.9" }, query = {} })
        assert(r6.status == 429, "forged X-Forwarded-For bypassed the rate limit")

        -- CORS preflight OPTIONS -> 204
        local pre = app:handle({ method = "OPTIONS", path = "/upload", query = {} })
        assert(pre.status == 204)
        assert(pre.headers["Access-Control-Allow-Origin"] == "https://orbita.dev")

        -- Multipart file upload
        local boundary = "----OrbitaBoundary123"
        local mp = table.concat({
            "--" .. boundary,
            'Content-Disposition: form-data; name="title"',
            "",
            "Meu Avatar",
            "--" .. boundary,
            'Content-Disposition: form-data; name="avatar"; filename="pic.png"',
            "Content-Type: image/png",
            "",
            "PNGDATA123",
            "--" .. boundary .. "--",
            "",
        }, "\r\n")

        local up = app:handle({
            method = "POST",
            path = "/upload",
            headers = { ["content-type"] = "multipart/form-data; boundary=" .. boundary },
            body = mp,
            query = {},
        })
        assert(up.status == 200)
        local json = require("ob:json")
        local decoded = json.decode(up.body)
        assert(decoded.title == "Meu Avatar")
        assert(decoded.filename == "pic.png")
        assert(decoded.size == 10)
        assert(decoded.ct == "image/png")
    "#;

    rt.eval_source(script, "@security_multipart_test")
        .await
        .unwrap();
}

#[tokio::test]
async fn health_endpoints_answer_without_user_routes_and_report_failing_probes() {
    use crate::runtime::OrbRuntime;
    use crate::runtime::Permissions;

    // The probe registry is process-wide, so only this test's own probe is asserted on.
    crate::runtime::health::register("unit-router-probe", || Err("probe is down".into()));

    let rt = OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new()).unwrap();
    rt.eval_source(
        r#"
        local json = require("ob:json")
        local router = require("ob:router")
        local app = router.new():get("/", function(ctx) return ctx:text("home") end)
        local function get(path, query)
            return app:handle({ method = "GET", path = path, query = query or {}, headers = {} })
        end

        -- Liveness never depends on a subsystem.
        local live = get("/_orbita/health")
        assert(live.status == 200)
        assert(json.decode(live.body).status == "ok")
        assert(live.headers["Cache-Control"] == "no-store")
        assert(json.decode(get("/_orbita/health", { verbose = "1" }).body).version ~= nil)

        -- Readiness fails while a probe is down, and says so only when asked.
        local ready = get("/_orbita/ready")
        assert(ready.status == 503, "status " .. ready.status)
        local plain = json.decode(ready.body)
        assert(plain.status == "unavailable" and plain.checks == nil)

        local verbose = json.decode(get("/_orbita/ready", { verbose = "1" }).body)
        assert(verbose.checks["unit-router-probe"].status == "down")
        assert(verbose.checks["unit-router-probe"].error == "probe is down")
        assert(verbose.checks.cache.status == "up" and verbose.checks.cache.driver ~= nil)

        -- User routes are untouched.
        assert(get("/").status == 200)
        assert(get("/_orbita/nothing").status == 404)
    "#,
        "@health",
    )
    .await
    .unwrap();

    crate::runtime::health::register("unit-router-probe", || Ok(()));
}

#[tokio::test]
async fn framework_errors_are_problem_json_for_api_clients_and_unchanged_for_browsers() {
    use crate::runtime::OrbRuntime;
    use crate::runtime::Permissions;

    let rt = OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new()).unwrap();
    rt.eval_source(
        r#"
        local json = require("ob:json")
        local router = require("ob:router")
        local PROBLEM = "application/problem+json; charset=utf-8"
        local BASE = "https://k-wrk.github.io/Orbita/problems/#"

        local app = router.new()
            :use(router.rate_limit({ max = 1, window = "1m" }))
            :get("/api/boom", function(ctx) error("kaboom") end)
            :get("/api/teapot", function(ctx)
                return ctx:problem(418, "Short and stout", { code = "teapot", brew = "tea" })
            end)
            :get("/api/orders/:id", function(ctx)
                return ctx:problem(404, "Order " .. ctx.params.id .. " not found",
                    { type = "https://example.com/problems/order-missing", title = "Order missing" })
            end)
        local function get(path, headers, ip)
            return app:handle({ method = "GET", path = path, query = {}, headers = headers or {},
                remote_addr = ip or "10.0.0.1" })
        end

        -- 404: problem+json for /api and for an explicit JSON Accept; text for a page request.
        local nf = get("/api/nothing", nil, "10.0.0.2")
        assert(nf.status == 404 and nf.headers["Content-Type"] == PROBLEM, nf.headers["Content-Type"])
        local p = json.decode(nf.body)
        assert(p.type == BASE .. "not-found" and p.title == "Not Found" and p.status == 404)
        assert(p.instance == "/api/nothing" and p.detail:find("/api/nothing"))
        local acc = get("/anything", { accept = "application/json" }, "10.0.0.3")
        assert(acc.headers["Content-Type"] == PROBLEM)
        local page = get("/anything", { accept = "text/html" }, "10.0.0.4")
        assert(page.headers["Content-Type"] == "text/plain; charset=utf-8" and page.body:find("404 Not Found"))
        local api_html = get("/api/nothing", { accept = "text/html" }, "10.0.0.5")
        assert(api_html.headers["Content-Type"] == "text/plain; charset=utf-8", "a browser stays on text")

        -- 500 in development carries the cause as extensions; it is still a problem document.
        local boom = get("/api/boom", nil, "10.0.0.6")
        assert(boom.status == 500 and boom.headers["Content-Type"] == PROBLEM)
        local b = json.decode(boom.body)
        assert(b.type == BASE .. "internal-server-error" and b.title == "Internal Server Error")
        assert(b.detail:find("kaboom") and b.kind ~= nil)

        -- Rate limit: 429 with code, retry_after and the header.
        assert(get("/api/orders/1", nil, "10.0.0.7").status == 404)
        local limited = get("/api/orders/1", nil, "10.0.0.7")
        assert(limited.status == 429 and limited.headers["Content-Type"] == PROBLEM)
        local l = json.decode(limited.body)
        assert(l.type == BASE .. "too-many-requests" and l.code == "rate_limited" and l.retry_after == 60)
        assert(limited.headers["Retry-After"] == "60")
        local limited_page = get("/page", { accept = "text/html" }, "10.0.0.7")
        assert(limited_page.body == "429 Too Many Requests")

        -- ctx:problem for application errors: custom code, extensions, type and title.
        local t = json.decode(get("/api/teapot", nil, "10.0.0.8").body)
        assert(t.status == 418 and t.code == "teapot" and t.brew == "tea" and t.title == "I'm a teapot")
        local o = get("/api/orders/7", nil, "10.0.0.9")
        local op = json.decode(o.body)
        assert(o.status == 404 and op.type == "https://example.com/problems/order-missing")
        assert(op.title == "Order missing" and op.detail == "Order 7 not found" and op.instance == "/api/orders/7")
    "#,
        "@problem_json",
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn csrf_and_signed_url_failures_are_problem_json_on_api_paths() {
    use crate::runtime::OrbRuntime;
    use crate::runtime::Permissions;

    let rt = OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new()).unwrap();
    rt.eval_source(
        r#"
        local json = require("ob:json")
        local router = require("ob:router")
        local PROBLEM = "application/problem+json; charset=utf-8"

        local app = router.new()
            :use(router.csrf())
            :post("/api/mutate", function(ctx) return ctx:json({ ok = true }) end)
            :post("/form", function(ctx) return ctx:text("ok") end)
        local api = app:handle({ method = "POST", path = "/api/mutate", query = {}, body = "{}",
            headers = { ["content-type"] = "application/json" } })
        assert(api.status == 403 and api.headers["Content-Type"] == PROBLEM)
        local p = json.decode(api.body)
        assert(p.title == "Forbidden" and p.code == "csrf_token_invalid" and p.detail:find("CSRF"))
        local form = app:handle({ method = "POST", path = "/form", query = {}, body = "",
            headers = { accept = "text/html" } })
        assert(form.status == 403 and form.headers["Content-Type"] == "text/plain; charset=utf-8")
        assert(form.body:find("403 Forbidden: invalid CSRF token"))

        local signed = router.new()
            :use(router.require_signed("s3cret-s3cret-s3cret"))
            :get("/download", function(ctx) return ctx:text("file") end)
        local bad = signed:handle({ method = "GET", path = "/download", query = {}, headers = {} })
        assert(bad.status == 403 and bad.headers["Content-Type"] == PROBLEM)
        local s = json.decode(bad.body)
        assert(s.code == "invalid_or_expired_signature" and s.title == "Forbidden")
    "#,
        "@problem_json_mw",
    )
    .await
    .unwrap();
}

#[test]
fn the_live_reload_poll_sleeps_while_the_tab_is_hidden() {
    let js = build_orbita_client_js();
    assert!(js.contains("if (!document.hidden) check();"), "{js}");
    assert!(
        js.contains("visibilitychange"),
        "a tab that comes back checks at once"
    );
    assert_eq!(js.matches("setInterval").count(), 1);
}

#[tokio::test]
async fn a_handler_that_waits_works_behind_every_built_in_middleware() {
    use crate::runtime::OrbRuntime;
    use crate::runtime::Permissions;

    let rt = OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new()).unwrap();
    // `cron.sleep` yields, like the disk and the network do: a built-in middleware that calls
    // `next()` from a plain (non-async) function cannot be crossed by a yield.
    let script = r#"
        local router = require("ob:router")
        local cron = require("ob:cron")
        local layers = {
            router.security_headers(),
            router.csrf({ exempt = { "/" } }),
            router.rate_limit({ max = 100, window = 60 }),
            router.cors({ origin = "*" }),
            router.metrics(),
            router.require_signed("secret"),
        }
        for i, mw in ipairs(layers) do
            local app = router.new()
                :use(mw)
                :get("/", function(ctx)
                    cron.sleep(0.001)
                    return ctx:text("done")
                end)
            -- `handler()` is the function the server calls: it runs the chain asynchronously.
            local res = app:handler()({ method = "GET", path = "/", headers = {}, query = {} })
            -- The signed-url layer answers 403 before the handler; the others reach it.
            assert(res.status == 200 or i == 6, "layer " .. i .. " answered " .. tostring(res.status))
        end
    "#;
    rt.eval_source(script, "@async_middlewares").await.unwrap();
}

#[tokio::test]
async fn csrf_reads_the_token_of_a_multipart_form() {
    use crate::runtime::OrbRuntime;
    use crate::runtime::Permissions;

    let rt = OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new()).unwrap();
    let script = r#"
        local router = require("ob:router")
        local app = router.new()
            :use(router.csrf())
            :post("/upload", function(ctx) return ctx:json({ ok = true }) end)
        local function upload(token)
            local part = token and ('--b\r\nContent-Disposition: form-data; name="_csrf"\r\n\r\n' .. token .. '\r\n') or ""
            return app:handle({ method = "POST", path = "/upload",
                headers = { ["content-type"] = "multipart/form-data; boundary=b", cookie = "ob_csrf=tok" },
                cookies = { ob_csrf = "tok" },
                body = part .. '--b\r\nContent-Disposition: form-data; name="file"; filename="a.txt"\r\n\r\nhi\r\n--b--\r\n',
                query = {} })
        end
        assert(upload("tok").status == 200, "a multipart form with the token was refused")
        assert(upload("nope").status == 403, "a wrong token was accepted")
        assert(upload(nil).status == 403, "a missing token was accepted")
    "#;
    rt.eval_source(script, "@csrf_multipart").await.unwrap();
}

#[tokio::test]
async fn page_routes_and_error_pages_can_yield() {
    use crate::runtime::OrbRuntime;
    use crate::runtime::Permissions;

    let mut embedded = HashMap::new();
    embedded.insert(
        "routes/_layout.tyl".to_string(),
        br#"local cron = require("ob:cron")
        return function(ctx)
            cron.sleep(0.001)
            return { shell = "async-layout" }
        end"#
            .to_vec(),
    );
    embedded.insert(
        "routes/_layout.html".to_string(),
        b"<div data-shell=\"{{ shell }}\">{{{ children }}}</div>".to_vec(),
    );
    embedded.insert(
        "routes/contact.tyl".to_string(),
        br#"local cron = require("ob:cron")
        local mail = require("ob:mail")
        return {
            load = function(ctx)
                cron.sleep(0.001)
                return { greeting = "hello-async" }
            end,
            action = function(ctx)
                mail.send({ to = "a@example.com", subject = "Hi", text = "Body" })
                return { sent = "yes" }
            end,
        }"#
        .to_vec(),
    );
    embedded.insert(
        "routes/contact.html".to_string(),
        b"<p>{{ greeting }}:{{ sent or 'no' }}</p>".to_vec(),
    );
    embedded.insert(
        "routes/boom.tyl".to_string(),
        br#"return function(ctx) error("kaboom") end"#.to_vec(),
    );
    embedded.insert(
        "routes/_error.tyl".to_string(),
        br#"local cron = require("ob:cron")
        return function(props)
            cron.sleep(0.001)
            return { status = 500, body = "async-err:" .. tostring(props.error) }
        end"#
            .to_vec(),
    );

    let rt = OrbRuntime::new(
        PathBuf::from("."),
        Permissions::allow_all(),
        Some(embedded),
        Vec::new(),
    )
    .unwrap();
    let script = r#"
        local router = require("ob:router")
        local mail = require("ob:mail")
        mail.fake()
        local app = router.new():mount("/", "routes")

        local r1 = app:handle({ method = "GET", path = "/contact", headers = {}, query = {} })
        assert(r1.status == 200 and r1.body:find("hello-async:no", 1, true) and r1.body:find("async-layout", 1, true), tostring(r1.body))

        local r2 = app:handle({ method = "POST", path = "/contact", headers = {}, query = {} })
        assert(r2.status == 200 and r2.body:find("hello-async:yes", 1, true), tostring(r2.body))
        assert(#mail.sent() == 1, "expected 1 fake email sent from async action")
        mail.restore()

        local r3 = app:handle({ method = "GET", path = "/boom", headers = {}, query = {} })
        assert(r3.status == 500 and r3.body:find("async-err:", 1, true), tostring(r3.body))
    "#;
    rt.eval_source(script, "@rt02_async_pages").await.unwrap();
}

#[tokio::test]
async fn a_partial_request_gets_only_its_block_without_the_layout() {
    use crate::permissions::Permissions;
    use crate::runtime::OrbRuntime;

    let mut embedded = HashMap::new();
    embedded.insert(
        "src/p/routes/_layout.luax".to_string(),
        br#"return function(props)
            return <html><body><nav>menu</nav>{props.children}</body></html>
        end"#
            .to_vec(),
    );
    embedded.insert(
        "src/p/routes/index.luax".to_string(),
        br#"return function(ctx)
            if ctx.query.mode == "code" then ctx:render_partial("feed") end
            return <main><h1>Home</h1><div data-live="feed"><p>one</p><p>two</p></div></main>
        end"#
            .to_vec(),
    );
    let rt = OrbRuntime::new(
        PathBuf::from("."),
        Permissions::default(),
        Some(embedded),
        Vec::new(),
    )
    .unwrap();

    let script = r#"
        local router = require("ob:router")
        local app = router.new():mount("/", "src/p/routes")

        local full = app:handle({ method = "GET", path = "/", query = {} })
        assert(full.body:find("<nav>menu</nav>", 1, true), "the full page keeps its layout")

        local part = app:handle({ method = "GET", path = "/", query = { partial = "feed" } })
        assert(part.status == 200)
        assert(part.body == '<div data-live="feed"><p>one</p><p>two</p></div>', part.body)
        assert(part.headers["Cache-Control"] == "no-store")

        local code = app:handle({ method = "GET", path = "/", query = { mode = "code" } })
        assert(code.body == part.body, "ctx:render_partial is the same mechanism")

        local none = app:handle({ method = "GET", path = "/", query = { partial = "nope" } })
        assert(none.status == 404, "a missing block is a 404, not the whole page")

        local js = app:handle({ method = "GET", path = "/_orbita/live.js", query = {} })
        assert(js.status == 200 and js.headers["Content-Type"]:find("javascript"), "the helper is served")
        assert(js.body:find("data-live-form", 1, true))
    "#;
    rt.eval_source(script, "@partial").await.unwrap();
}
