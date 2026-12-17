//! One scenario, every store: the generated CRUD of a resource must behave the same on SQLite,
//! PostgreSQL, MySQL and MongoDB (create, list, sort, filter, page, unique, validation, update, delete).
//!
//! SQLite always runs. The others run when the CI service variables name a server
//! (`ORBITA_TEST_PG_URL`, `ORBITA_TEST_MYSQL_URL`, `ORBITA_TEST_MONGO_URL`), like the other
//! service tests. The scenario is a Lua test file with the expected values written once; an engine
//! that answers differently fails it, and the failure names the engine.

use std::path::PathBuf;
use std::process::Command;

const SCENARIO: &str = r#"
local json = require("ob:json")
local router = require("ob:router")

local function app()
    local a = router.new()
    require("./routes")(a)
    return a
end

local function request(a, method, path, body, query)
    return a:handle({
        method = method,
        path = path,
        query = query,
        headers = { ["content-type"] = "application/json" },
        body = body and json.encode(body) or nil,
    })
end

local function names(res)
    local out = {}
    for _, g in ipairs(json.decode(res.body).gadgets) do
        out[#out + 1] = g.name
    end
    return table.concat(out, ",")
end

local function id_of(record)
    return record.id or record._id
end

local function truthy(v)
    return v == true or v == 1
end

describe("every store gives the same CRUD", function()
    test("the whole scenario", function()
        local a = app()

        -- A shared server keeps rows between runs: start empty.
        local old = json.decode(request(a, "GET", "/api/v1/gadgets", nil, { per_page = "200" }).body).gadgets
        for _, g in ipairs(old) do
            request(a, "DELETE", "/api/v1/gadgets/" .. tostring(id_of(g)))
        end

        local ids = {}
        for _, g in ipairs({
            { name = "alpha", qty = 3, price = 9.5, done = true },
            { name = "bravo", qty = 1, price = 0.25, done = false },
            { name = "charlie", qty = 2, price = 100, done = true },
        }) do
            local res = request(a, "POST", "/api/v1/gadgets", g)
            expect(res.status).to_be(201)
            local rec = json.decode(res.body).gadget
            expect(rec.name).to_be(g.name)
            expect(rec.qty).to_be(g.qty)
            expect(rec.price).to_be(g.price)
            expect(truthy(rec.done)).to_be(g.done)
            ids[g.name] = id_of(rec)
        end

        -- Sort, in both directions, and by a text column.
        expect(names(request(a, "GET", "/api/v1/gadgets", nil, { sort = "qty" }))).to_be("bravo,charlie,alpha")
        expect(names(request(a, "GET", "/api/v1/gadgets", nil, { sort = "-qty" }))).to_be("alpha,charlie,bravo")
        expect(names(request(a, "GET", "/api/v1/gadgets", nil, { sort = "name" }))).to_be("alpha,bravo,charlie")

        -- Pages: the total counts everything, the page only its slice.
        local page = request(a, "GET", "/api/v1/gadgets", nil, { sort = "name", per_page = "2", page = "2" })
        local body = json.decode(page.body)
        expect(body.total).to_be(3)
        expect(body.page).to_be(2)
        expect(body.per_page).to_be(2)
        expect(names(page)).to_be("charlie")

        -- Filters: an integer, a text, a boolean and the free-text search.
        local by_qty = request(a, "GET", "/api/v1/gadgets", nil, { qty = "2" })
        expect(json.decode(by_qty.body).total).to_be(1)
        expect(names(by_qty)).to_be("charlie")
        expect(names(request(a, "GET", "/api/v1/gadgets", nil, { name = "alpha" }))).to_be("alpha")
        local done = request(a, "GET", "/api/v1/gadgets", nil, { done = "true", sort = "name" })
        expect(json.decode(done.body).total).to_be(2)
        expect(names(done)).to_be("alpha,charlie")
        local not_done = request(a, "GET", "/api/v1/gadgets", nil, { done = "false" })
        expect(names(not_done)).to_be("bravo")
        expect(names(request(a, "GET", "/api/v1/gadgets", nil, { q = "lph" }))).to_be("alpha")

        -- A unique value twice is a 409; a missing required one is a 422 problem document.
        expect(request(a, "POST", "/api/v1/gadgets", { name = "alpha", qty = 9 }).status).to_be(409)
        local missing = request(a, "POST", "/api/v1/gadgets", { qty = 9 })
        expect(missing.status).to_be(422)
        expect(json.decode(missing.body).code).to_be("validation_failed")

        -- Read one back; update it; the change is what a read finds next.
        local one = request(a, "GET", "/api/v1/gadgets/" .. tostring(ids.alpha))
        expect(one.status).to_be(200)
        expect(json.decode(one.body).gadget.name).to_be("alpha")
        local put = request(a, "PUT", "/api/v1/gadgets/" .. tostring(ids.alpha), { name = "alpha", qty = 10, price = 1.5, done = false })
        expect(put.status).to_be(200)
        local after = json.decode(request(a, "GET", "/api/v1/gadgets/" .. tostring(ids.alpha)).body).gadget
        expect(after.qty).to_be(10)
        expect(after.price).to_be(1.5)
        expect(truthy(after.done)).to_be(false)

        -- Delete: once is a 200, then the record is gone (404) and deleting again is a 404 too.
        expect(request(a, "DELETE", "/api/v1/gadgets/" .. tostring(ids.bravo)).status).to_be(200)
        expect(request(a, "GET", "/api/v1/gadgets/" .. tostring(ids.bravo)).status).to_be(404)
        expect(request(a, "DELETE", "/api/v1/gadgets/" .. tostring(ids.bravo)).status).to_be(404)

        -- An id that was never there, in either id shape, is a 404 and never an error.
        expect(request(a, "GET", "/api/v1/gadgets/999999").status).to_be(404)
        expect(request(a, "GET", "/api/v1/gadgets/not-an-id").status).to_be(404)

        local rest = request(a, "GET", "/api/v1/gadgets", nil, { sort = "name" })
        expect(json.decode(rest.body).total).to_be(2)
        expect(names(rest)).to_be("alpha,charlie")
    end)
end)
"#;

struct Engine {
    name: &'static str,
    store: &'static str,
    env: Vec<(&'static str, String)>,
    migrate: bool,
}

fn engines() -> Vec<Engine> {
    let mut v = vec![Engine {
        name: "sqlite",
        store: "sql",
        env: Vec::new(),
        migrate: true,
    }];
    for (name, var) in [
        ("postgres", "ORBITA_TEST_PG_URL"),
        ("mysql", "ORBITA_TEST_MYSQL_URL"),
    ] {
        if let Ok(url) = std::env::var(var) {
            v.push(Engine {
                name,
                store: "sql",
                env: vec![("DATABASE_URL", url)],
                migrate: true,
            });
        }
    }
    if let Ok(url) = std::env::var("ORBITA_TEST_MONGO_URL") {
        v.push(Engine {
            name: "mongodb",
            store: "mongo",
            env: vec![("MONGODB_URL", format!("{url}_conformance"))],
            migrate: false,
        });
    }
    v
}

fn ob(dir: &PathBuf, args: &[&str], env: &[(&str, String)]) -> (bool, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_ob"));
    c.args(args)
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .env("CI", "1");
    for (k, v) in env {
        c.env(k, v);
    }
    let out = c.output().expect("failed to run ob");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.success(), text)
}

fn run_engine(e: &Engine) -> Result<(), String> {
    let dir = std::env::temp_dir().join(format!(
        "ob-store-conformance-{}-{}",
        std::process::id(),
        e.name
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let step = |args: &[&str]| -> Result<String, String> {
        let (ok, text) = ob(&dir, args, &e.env);
        if ok {
            Ok(text)
        } else {
            Err(format!(
                "[{}] `ob {}` failed:\n{text}",
                e.name,
                args.join(" ")
            ))
        }
    };
    step(&["init", "--api", "--no-agent"])?;
    step(&[
        "g",
        "resource",
        "gadget",
        "name:string:required:unique",
        "qty:integer",
        "price:real",
        "done:boolean",
        "--store",
        e.store,
    ])?;
    let app = std::fs::read_to_string(dir.join("src/app.tyl"))
        .unwrap()
        .replace(
            "    register_items(app)",
            "    register_items(app)\n    require(\"./apps/gadget/routes\")(app)",
        );
    std::fs::write(dir.join("src/app.tyl"), app).unwrap();
    std::fs::write(dir.join("src/apps/gadget/conformance_test.tyl"), SCENARIO).unwrap();
    if e.migrate {
        step(&["db", "migrate", "--yes"])?;
    }
    let text = step(&["test", "src/apps/gadget/conformance_test.tyl"])
        .map_err(|t| format!("[{}] the scenario fails on this store:\n{t}", e.name))?;
    if !text.contains("0 failed") {
        return Err(format!("[{}] the scenario did not pass:\n{text}", e.name));
    }
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn every_store_answers_the_same_scenario_the_same_way() {
    let mut failures = Vec::new();
    let mut ran = Vec::new();
    for e in engines() {
        ran.push(e.name);
        if let Err(msg) = run_engine(&e) {
            failures.push(msg);
        }
    }
    assert!(ran.contains(&"sqlite"));
    assert!(
        failures.is_empty(),
        "stores that differ ({} ran: {ran:?}):\n\n{}",
        ran.len(),
        failures.join("\n\n")
    );
}
