//! `ob:admin`: generated admin interface over SQL (`ob:db`), MongoDB (`ob:mongo`), or custom
//! data sources, configured automatically from `resources/<name>.toml` and `[admin]` in
//! `config.toml`.

use mlua::prelude::*;
use sha2::{Digest, Sha256};

use crate::config::AppConfig;
use crate::generator::{load_resource, resource_names};
use crate::runtime::stdlib::RuntimeContext;

const SOURCE: &str = include_str!("admin.lua");
const SOURCES_LIB: &str = include_str!("admin_sources.lua");
const ADMIN_CSS: &str = include_str!("admin.css");

fn css_etag() -> String {
    let mut hasher = Sha256::new();
    hasher.update(ADMIN_CSS.as_bytes());
    let digest = hex::encode(hasher.finalize());
    format!("\"{}\"", &digest[..16])
}

fn load_resources_table(lua: &Lua, project_dir: &std::path::Path) -> LuaResult<LuaTable> {
    let tbl = lua.create_table()?;
    let Ok(names) = resource_names(project_dir) else {
        return Ok(tbl);
    };
    for name in names {
        let Ok(res) = load_resource(project_dir, &name) else {
            continue;
        };
        let entry = lua.create_table()?;
        entry.set("name", res.name.as_str())?;
        entry.set("table", res.table_name())?;
        entry.set("label", res.table_name())?;
        entry.set("list", res.admin.list.clone())?;
        entry.set("search", res.admin.search.clone())?;
        entry.set("filters", res.admin.filters.clone())?;
        if let Some(ref order) = res.admin.order {
            entry.set("order", order.as_str())?;
        }
        if let Some(pp) = res.admin.per_page.or(res.per_page) {
            entry.set("per_page", pp)?;
        }
        let fields = lua.create_table()?;
        for (i, f) in res.fields.iter().enumerate() {
            let ft = lua.create_table()?;
            ft.set("name", f.name.as_str())?;
            ft.set("kind", f.kind.name())?;
            ft.set("required", f.required)?;
            ft.set("hidden", f.hidden)?;
            ft.set("readonly", f.readonly)?;
            if !f.one_of.is_empty() {
                ft.set("one_of", f.one_of.clone())?;
            }
            if let Some(ref r) = f.references {
                ft.set("references", r.as_str())?;
            }
            fields.set(i + 1, ft)?;
        }
        entry.set("fields", fields)?;
        tbl.set(res.table_name(), entry)?;
    }
    Ok(tbl)
}

pub fn build_admin_module(lua: &Lua, ctx: &RuntimeContext) -> LuaResult<LuaTable> {
    let sources: LuaTable = lua.load(SOURCES_LIB).set_name("=ob:admin_sources").eval()?;
    let admin: LuaTable = lua.load(SOURCE).set_name("=ob:admin").eval()?;
    admin.set("sources", sources)?;

    let etag = css_etag();
    admin.set("_css", lua.create_function(|_, ()| Ok(ADMIN_CSS))?)?;
    admin.set(
        "_css_etag",
        lua.create_function(move |_, ()| Ok(etag.clone()))?,
    )?;

    let project_dir_cfg = ctx.project_dir.clone();
    admin.set(
        "_config",
        lua.create_function(move |lua, ()| {
            let cfg = AppConfig::load(&project_dir_cfg);
            let merged = AppConfig::load_merged_toml(&project_dir_cfg);
            let queue_enabled = merged.as_table().is_some_and(|t| t.contains_key("queue"));
            let out = lua.create_table()?;
            out.set("theme", cfg.admin.theme)?;
            out.set("accent", cfg.admin.accent)?;
            out.set("title", cfg.admin.title)?;
            out.set("queue_enabled", queue_enabled)?;
            Ok(out)
        })?,
    )?;

    let project_dir_res = ctx.project_dir.clone();
    admin.set(
        "_resources",
        lua.create_function(move |lua, ()| load_resources_table(lua, &project_dir_res))?,
    )?;

    Ok(admin)
}

#[cfg(test)]
mod tests {
    use crate::runtime::{OrbRuntime, Permissions};
    use std::path::PathBuf;

    #[test]
    fn embedded_admin_css_stays_small_and_offline() {
        assert!(super::ADMIN_CSS.len() < 100 * 1024);
        assert!(!super::ADMIN_CSS.contains("http://"));
        assert!(!super::ADMIN_CSS.contains("https://"));
    }

    #[tokio::test]
    async fn the_admin_runs_a_full_crud_cycle_from_the_schema() {
        let rt =
            OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new()).unwrap();
        rt.eval_source(
            r#"
            local db = require("ob:db")
            local router = require("ob:router")
            local admin = require("ob:admin")
            local conn = db.connect(":memory:")
            local Items = conn:table("admin_items", {
                id = db.integer():primary_key():auto_increment(),
                name = db.text():not_null(),
                price = db.real():default(0),
                notes = db.text(),
                created_at = db.datetime():default_now(),
            })
            conn:create_tables(Items)

            local cols = Items:columns()
            assert(#cols == 5 and cols[1].name == "id" and cols[1].primary_key and cols[1].auto_increment)

            local ok, err = pcall(admin.mount, router.new(), { Items }, {})
            assert(not ok and tostring(err):find("guard"), "mounted without a guard")

            local allowed = true
            local app = router.new()
            admin.mount(app, { Items }, { guard = function(ctx) return allowed end })
            local function req(method, path, body)
                return app:handle({ method = method, path = path, query = {},
                    headers = { ["content-type"] = "application/x-www-form-urlencoded", accept = "text/html" },
                    body = body or "" })
            end

            allowed = false
            local denied = req("GET", "/admin")
            assert(denied.status == 403 and not denied.body:find("admin_items"), "guard did not stop the request")
            allowed = true

            local index = req("GET", "/admin")
            assert(index.status == 200 and index.body:find("admin_items"))
            assert(index.body:find('/admin/assets/admin.css', 1, true), "missing embedded stylesheet link")
            assert(not index.body:find("<style>", 1, true), "must not emit inline <style>")

            -- Embedded CSS serves with ETag and 304 on If-None-Match
            local css = req("GET", "/admin/assets/admin.css")
            assert(css.status == 200 and css.headers["ETag"] ~= nil)
            local cached = app:handle({ method = "GET", path = "/admin/assets/admin.css", query = {},
                headers = { ["if-none-match"] = css.headers["ETag"] } })
            assert(cached.status == 304)

            assert(req("GET", "/admin/nope").status == 404)

            local form = req("GET", "/admin/admin_items/new")
            assert(form.status == 200)
            assert(form.body:find('name="name"') and form.body:find('name="price"') and form.body:find('name="notes"'))
            assert(not form.body:find('name="id"') and not form.body:find('name="created_at"'))
            assert(form.body:find('step="any"'), "REAL column should accept decimals")

            local made = req("POST", "/admin/admin_items", "name=%3Cscript%3Ealert(1)%3C%2Fscript%3E&price=9.5&notes=")
            assert(made.status == 302 or made.status == 303, "create status " .. made.status)
            local row = Items:select():order_by("id", "desc"):first()
            assert(row.price == 9.5 and row.name == "<script>alert(1)</script>")
            local list = req("GET", "/admin/admin_items")
            assert(list.status == 200 and not list.body:find("<script>alert"), "stored markup was not escaped")
            assert(list.body:find("&lt;script&gt;"))

            local missing = req("POST", "/admin/admin_items", "name=&price=1")
            assert(missing.status == 422 and missing.body:find("name is required"))
            local bad = req("POST", "/admin/admin_items", "name=x&price=abc")
            assert(bad.status == 422 and bad.body:find("price must be a number"))
            assert(Items:count() == 1, "an invalid form stored a row")

            req("POST", "/admin/admin_items", "name=ok&created_at=1999-01-01&id=777")
            assert(Items:find(777) == nil, "id was mass-assigned")

            local id = row.id
            local edit = req("GET", "/admin/admin_items/" .. id .. "/edit")
            assert(edit.status == 200 and edit.body:find("Delete"))
            assert(req("GET", "/admin/admin_items/99999/edit").status == 404)
            req("POST", "/admin/admin_items/" .. id, "name=renamed&price=12")
            local after = Items:find(id)
            assert(after.name == "renamed" and after.price == 12)
            req("POST", "/admin/admin_items/" .. id .. "/delete")
            assert(Items:find(id) == nil)
        "#,
            "@admin_crud",
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn admin_supports_memory_source_resources_themes_fk_selectors_and_queue_page() {
        let dir = std::env::temp_dir().join(format!("orbita-a01-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("resources")).unwrap();
        std::fs::write(
            dir.join("config.toml"),
            "[admin]\ntheme = \"sunset\"\naccent = \"#10b981\"\ntitle = \"Ops\"\n\n[queue]\ndriver = \"sync\"\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("resources/task.toml"),
            r#"
[resource]
name = "task"
table = "tasks"
per_page = 10

[admin]
list = ["id", "title", "project_id"]
search = ["title"]
filters = ["status"]
order = "-id"

[[fields]]
name = "title"
kind = "string"
required = true

[[fields]]
name = "status"
kind = "string"
one_of = ["open", "done"]

[[fields]]
name = "secret_note"
kind = "string"
hidden = true

[[fields]]
name = "project_id"
kind = "integer"
references = "projects"
"#,
        )
        .unwrap();

        let rt = OrbRuntime::new(dir.clone(), Permissions::allow_all(), None, Vec::new()).unwrap();
        rt.eval_source(
            r#"
            local router = require("ob:router")
            local admin = require("ob:admin")

            -- A-01: fake in-memory source proves the interface is store-agnostic
            local projects = admin.sources.from_memory({
                name = "projects",
                label = "Projects",
                fields = {
                    { name = "id", kind = "integer", primary_key = true, auto_increment = true },
                    { name = "name", kind = "text", required = true },
                },
                rows = { { id = 1, name = "Apollo" }, { id = 2, name = "Gemini" } },
            })
            local tasks = admin.sources.from_memory({
                name = "tasks",
                label = "Tasks",
                fields = {
                    { name = "id", kind = "integer", primary_key = true, auto_increment = true },
                    { name = "title", kind = "text", required = true },
                    { name = "status", kind = "text", one_of = { "open", "done" } },
                    { name = "secret_note", kind = "text", hidden = true },
                    { name = "project_id", kind = "integer", references = "projects" },
                },
                rows = {
                    { id = 1, title = "Launch", status = "open", secret_note = "TOPSECRET", project_id = 1 },
                    { id = 2, title = "Orbit", status = "done", secret_note = "HIDDEN", project_id = 2 },
                },
            })

            local app = router.new()
            admin.mount(app, { projects, tasks }, { guard = function() return true end })

            -- A-05: theme & accent from [admin] in config.toml
            local home = app:handle({ method = "GET", path = "/admin", query = {}, headers = {} })
            assert(home.status == 200)
            assert(home.body:find('data-theme="sunset"', 1, true), home.body)
            assert(home.body:find('#10b981', 1, true), home.body)
            assert(home.body:find('/admin/queue', 1, true), "queue link missing when [queue] configured")

            -- A-02 & A-07: hidden field absent, FK renders referenced label ("Apollo") in list & <select> in form
            local list = app:handle({ method = "GET", path = "/admin/tasks", query = {}, headers = {} })
            assert(list.status == 200)
            assert(not list.body:find("TOPSECRET", 1, true), "hidden field leaked in list")
            assert(list.body:find("Apollo", 1, true), "FK label missing in list")

            local filtered = app:handle({ method = "GET", path = "/admin/tasks", query = { q = "Launch" }, headers = {} })
            assert(filtered.body:find("Launch", 1, true) and not filtered.body:find("Orbit", 1, true))

            local form = app:handle({ method = "GET", path = "/admin/tasks/new", query = {}, headers = {} })
            assert(form.body:find('<select name="project_id"', 1, true), "FK select missing")
            assert(form.body:find("Apollo", 1, true) and form.body:find("Gemini", 1, true))
            assert(not form.body:find("secret_note", 1, true), "hidden field in form")

            -- A-06: queue page renders behind guard
            local qpage = app:handle({ method = "GET", path = "/admin/queue", query = {}, headers = {} })
            assert(qpage.status == 200 and qpage.body:find("Failed jobs", 1, true))
        "#,
            "@admin_v0912",
        )
        .await
        .unwrap();

        let _ = std::fs::remove_dir_all(&dir);
    }
}
