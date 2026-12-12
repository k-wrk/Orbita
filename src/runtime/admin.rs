//! `ob:admin` (EXPERIMENTAL spike, DX-14): a minimal CRUD interface generated from the schema of
//! `ob:db` tables, in the spirit of Django admin.
//!
//! It is written in Lua (`admin.lua`) on top of `Table:columns()`, so it uses only public
//! surface. It is not part of the frozen 1.0 surface until the decision recorded in the
//! roadmap is made.

use mlua::prelude::*;

const SOURCE: &str = include_str!("admin.lua");

pub fn build_admin_module(lua: &Lua) -> LuaResult<LuaTable> {
    lua.load(SOURCE).set_name("=ob:admin").eval::<LuaTable>()
}

#[cfg(test)]
mod tests {
    use crate::runtime::{OrbRuntime, Permissions};
    use std::path::PathBuf;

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

            -- columns() describes the schema: primary key first, then alphabetical
            local cols = Items:columns()
            assert(#cols == 5 and cols[1].name == "id" and cols[1].primary_key and cols[1].auto_increment)
            local by = {}
            for _, c in ipairs(cols) do by[c.name] = c end
            assert(cols[2].name == "created_at" and cols[3].name == "name" and cols[4].name == "notes")
            assert(by.name.not_null and by.name.type == "TEXT")
            assert(by.price.type == "REAL" and by.price.default == "0")
            assert(Items:table_name() == "admin_items" and Items:primary_key() == "id")

            -- an admin without a guard is refused at mount time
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

            -- guard: a refusal is a 403 and shows nothing
            allowed = false
            local denied = req("GET", "/admin")
            assert(denied.status == 403 and not denied.body:find("admin_items"), "guard did not stop the request")
            allowed = true

            local index = req("GET", "/admin")
            assert(index.status == 200 and index.body:find("admin_items"))
            assert(req("GET", "/admin/nope").status == 404)

            -- the new form has the editable columns only (no id, no created_at)
            local form = req("GET", "/admin/admin_items/new")
            assert(form.status == 200)
            assert(form.body:find('name="name"') and form.body:find('name="price"') and form.body:find('name="notes"'))
            assert(not form.body:find('name="id"') and not form.body:find('name="created_at"'))
            assert(form.body:find('step="any"'), "REAL column should accept decimals")

            -- create: markup is escaped on the way out
            local made = req("POST", "/admin/admin_items", "name=%3Cscript%3Ealert(1)%3C%2Fscript%3E&price=9.5&notes=")
            assert(made.status == 302 or made.status == 303, "create status " .. made.status)
            local row = Items:select():order_by("id", "desc"):first()
            assert(row.price == 9.5 and row.name == "<script>alert(1)</script>")
            local list = req("GET", "/admin/admin_items")
            assert(list.status == 200 and not list.body:find("<script>alert"), "stored markup was not escaped")
            assert(list.body:find("&lt;script&gt;"))

            -- validation: a missing required field and a non-number are 422 with the form back
            local missing = req("POST", "/admin/admin_items", "name=&price=1")
            assert(missing.status == 422 and missing.body:find("name is required"))
            local bad = req("POST", "/admin/admin_items", "name=x&price=abc")
            assert(bad.status == 422 and bad.body:find("price must be a number"))
            assert(Items:count() == 1, "an invalid form stored a row")

            -- mass assignment: a column the form does not own cannot be set
            req("POST", "/admin/admin_items", "name=ok&created_at=1999-01-01&id=777")
            assert(Items:find(777) == nil, "id was mass-assigned")

            -- edit + update + delete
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
            "@admin_spike",
        )
        .await
        .unwrap();
    }
}
