//! A file route with `load` and no template.

use std::collections::HashMap;
use std::path::PathBuf;

#[tokio::test]
async fn a_route_with_only_load_can_redirect() {
    use crate::runtime::OrbRuntime;
    use crate::runtime::Permissions;

    let mut embedded = HashMap::new();
    embedded.insert(
        "load_only_pages/go.tyl".to_string(),
        br#"return { load = function(ctx) return ctx:redirect("/home") end }"#.to_vec(),
    );
    embedded.insert(
        "load_only_pages/plain.tyl".to_string(),
        br#"return { load = function(ctx) return { a = 1 } end }"#.to_vec(),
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
        local app = router.new():mount("/", "load_only_pages")
        local r = app:handle({ method = "GET", path = "/go", headers = {}, query = {} })
        assert(r.status == 302 or r.status == 303, "redirect-only route: " .. tostring(r.status))
        local p = app:handle({ method = "GET", path = "/plain", headers = {}, query = {} })
        assert(p.status == 405, "load without a template and without a response stays 405: " .. tostring(p.status))
    "#;
    rt.eval_source(script, "@load_only_route").await.unwrap();
}
