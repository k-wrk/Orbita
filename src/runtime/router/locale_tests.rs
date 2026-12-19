//! A language per request (`router.locale`, `t()` in templates, `ctx:validate`) and the page data a layout can read.

use std::collections::HashMap;
use std::path::PathBuf;

#[tokio::test]
async fn the_request_picks_the_language_of_templates_and_validation_messages() {
    use crate::runtime::OrbRuntime;
    use crate::runtime::Permissions;

    let mut embedded = HashMap::new();
    embedded.insert(
        "locale_pages/_layout.html".to_string(),
        b"<title>{{ ctx.page.title or 'App' }}</title><main>{{{ children }}}</main>".to_vec(),
    );
    embedded.insert(
        "locale_pages/index.tyl".to_string(),
        br#"return { load = function(ctx) return { title = "Inbox" } end }"#.to_vec(),
    );
    embedded.insert(
        "locale_pages/index.html".to_string(),
        b"<h1>{{ t('Save changes. Now.') }}</h1><p>{{ t('Hello :name', { name = 'Ana' }) }}</p><i>{{ t('Untranslated') }}</i>"
            .to_vec(),
    );
    embedded.insert(
        "locales/pt-BR.toml".to_string(),
        b"\"Save changes. Now.\" = \"Salvar agora.\"\n\"Hello :name\" = \"Ol\xc3\xa1 :name\"\n[validation]\nrequired = \"Obrigat\xc3\xb3rio\"\n"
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
        local app = router.new()
            :use(router.locale({ supported = { "en", "pt-BR" }, default = "en" }))
            :post("/check", function(ctx)
                local _, errs = ctx:validate({ name = "required" })
                return ctx:json({ locale = ctx.locale, name = errs and errs.name })
            end)
            :mount("/", "locale_pages")
        local function get(path, headers, method)
            return app:handle({ method = method or "GET", path = path, headers = headers or {}, query = {} })
        end

        -- The page returns { title }, the layout reads it as ctx.page.title.
        local en = get("/", {})
        assert(en.status == 200, tostring(en.body))
        assert(en.body:find("<title>Inbox</title>", 1, true), en.body)
        -- Nothing translated: the sentence is its own text.
        assert(en.body:find("Save changes. Now.", 1, true) and en.body:find("Hello Ana", 1, true), en.body)

        -- Accept-Language picks pt-BR for this request only.
        local pt = get("/", { ["accept-language"] = "pt-BR,pt;q=0.9,en;q=0.8" })
        assert(pt.body:find("Salvar agora.", 1, true), pt.body)
        assert(pt.body:find("Ol\xc3\xa1 Ana", 1, true), pt.body)
        assert(pt.body:find("<i>Untranslated</i>", 1, true), pt.body)
        local again = get("/", {})
        assert(again.body:find("Save changes. Now.", 1, true), again.body)

        -- Validation messages follow the request language too.
        local v = get("/check", { ["accept-language"] = "pt-BR", ["content-type"] = "application/json" }, "POST")
        assert(v.body:find("Obrigat\xc3\xb3rio", 1, true) and v.body:find("pt-BR", 1, true), v.body)
        local e = get("/check", { ["content-type"] = "application/json" }, "POST")
        assert(e.body:find("required", 1, true) and not e.body:find("Obrigat", 1, true), e.body)

        -- ?lang= wins and is remembered in a cookie.
        local q = app:handle({ method = "GET", path = "/", headers = { ["accept-language"] = "en" }, query = { lang = "pt-BR" } })
        assert(q.body:find("Salvar agora.", 1, true), q.body)
        assert((q.headers["Set-Cookie"] or ""):find("lang=pt-BR", 1, true), tostring(q.headers["Set-Cookie"]))
        local c = get("/", { cookie = "lang=pt-BR" })
        assert(c.body:find("Salvar agora.", 1, true), c.body)

        assert(not pcall(router.locale, {}), "supported is required")
    "#;
    rt.eval_source(script, "@locale_requests").await.unwrap();
}
