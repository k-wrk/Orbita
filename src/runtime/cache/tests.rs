use super::*;

#[test]
fn etag_matching_handles_weak_and_multi() {
    assert!(etag_matches("\"abc123\"", "\"abc123\""));
    assert!(etag_matches("W/\"abc123\"", "\"abc123\""));
    assert!(etag_matches("\"other\", \"abc123\"", "\"abc123\""));
    assert!(etag_matches("*", "\"abc123\""));
    assert!(!etag_matches("\"other\"", "\"abc123\""));
}

#[test]
fn cache_store_ttl_prefix_and_lru_eviction() {
    let mut store = CacheStore::new();
    store.max_entries = 2;

    store.set(
        "user:1".into(),
        serde_json::json!({"name": "Ana"}),
        Some(60.0),
    );
    std::thread::sleep(Duration::from_millis(5));
    store.set(
        "user:2".into(),
        serde_json::json!({"name": "Bob"}),
        Some(60.0),
    );
    // Touch user:1 so user:2 becomes least recently used
    std::thread::sleep(Duration::from_millis(5));
    assert!(store.get("user:1").is_some());

    // Inserting user:3 should evict user:2 (LRU)
    store.set(
        "user:3".into(),
        serde_json::json!({"name": "Caio"}),
        Some(60.0),
    );
    assert!(store.has("user:1"));
    assert!(!store.has("user:2"));
    assert!(store.has("user:3"));

    // Prefix delete
    assert_eq!(store.delete_prefix("user:"), 2);
    assert_eq!(store.entries.len(), 0);

    // TTL expiration
    store.set("ephemeral".into(), serde_json::json!(42), Some(0.02));
    assert!(store.has("ephemeral"));
    std::thread::sleep(Duration::from_millis(30));
    assert!(!store.has("ephemeral"));
    assert!(store.get("ephemeral").is_none());
}

#[tokio::test]
async fn end_to_end_three_layer_cache_in_runtime() {
    use crate::permissions::Permissions;
    use crate::runtime::OrbRuntime;

    let mut embedded = HashMap::new();
    embedded.insert(
        "public/styles.css".to_string(),
        b"body { color: #2563eb; }".to_vec(),
    );
    embedded.insert(
        "src/routes/index.html".to_string(),
        b"<link rel=\"stylesheet\" href=\"{{ asset('styles.css') }}\" /><h1>{{ title }}</h1>"
            .to_vec(),
    );
    embedded.insert(
        "src/routes/index.tyl".to_string(),
        br#"
        return {
            load = function(ctx)
                return { title = ctx.query.t or "Home" }
            end
        }
        "#
        .to_vec(),
    );

    let rt = OrbRuntime::new(
        std::path::PathBuf::from("."),
        Permissions::allow_all(),
        Some(embedded),
        vec![],
    )
    .unwrap();

    let code = r#"
        local router = require("ob:router")
        local cache = require("ob:cache")
        local html = require("ob:html")

        cache.clear()
        local app = router.new()
            :static("/public", "public")
            :mount("/", "src/routes")

        -- Layer 1 + Layer 2 asset() helper in paired template
        local r1 = app:handle({ method = "GET", path = "/", query = { t = "Alpha" }, headers = {} })
        assert(r1.status == 200, "r1=" .. tostring(r1.status) .. " body=" .. tostring(r1.body))
        assert(r1.body:find("<h1>Alpha</h1>", 1, true) ~= nil)
        assert(r1.body:find("/public/styles.css?v=", 1, true) ~= nil)

        -- Same cached compiled template, different dynamic data!
        local r2 = app:handle({ method = "GET", path = "/", query = { t = "Beta" }, headers = {} })
        assert(r2.status == 200)
        assert(r2.body:find("<h1>Beta</h1>", 1, true) ~= nil)

        -- Layer 2: ETag + Cache-Control + 304 Not Modified
        local asset_url = html.asset("styles.css")
        assert(asset_url:find("^/public/styles%.css%?v=[0-9a-f]+$") ~= nil)
        local v_hash = asset_url:match("%?v=([0-9a-f]+)$")

        local s1 = app:handle({
            method = "GET",
            path = "/public/styles.css",
            query = { v = v_hash },
            headers = {}
        })
        assert(s1.status == 200)
        local etag = s1.headers["ETag"]
        assert(etag ~= nil and #etag > 4)
        -- This project is not in production, so the file is revalidated; `immutable` for a hashed
        -- URL in production is covered by `static_cache_control`'s unit test.
        assert(s1.headers["Cache-Control"] == "no-cache")

        local s2 = app:handle({
            method = "GET",
            path = "/public/styles.css",
            query = { v = v_hash },
            headers = { ["If-None-Match"] = etag }
        })
        assert(s2.status == 304)
        assert(s2.body == "")

        -- Layer 3: ob:cache remember + prefix invalidation + stats
        local calls = 0
        local v1 = cache.remember("product:42", 60, function()
            calls = calls + 1
            return { id = 42, name = "Orbita Pro" }
        end)
        local v2 = cache.remember("product:42", 60, function()
            calls = calls + 1
            return { id = 42, name = "ShouldNotRun" }
        end)
        assert(calls == 1)
        assert(v1.name == "Orbita Pro" and v2.name == "Orbita Pro")

        cache.set("product:43", { id = 43 }, 60)
        local deleted = cache.delete_prefix("product:")
        assert(deleted == 2)
        assert(not cache.has("product:42"))

        local st = cache.stats()
        assert(st.templates_cached >= 1)
        assert(st.assets_cached >= 1)
        assert(st.hits >= 1)
    "#;

    rt.eval_source(code, "@cache_e2e_test").await.unwrap();
}
