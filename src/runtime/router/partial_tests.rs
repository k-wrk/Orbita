use super::*;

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
