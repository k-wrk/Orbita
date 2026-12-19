//! The Lua a resource turns into. Everything named `*.generated.tyl` is rewritten by
//! `ob resource apply`; the other files are written once and belong to the project.

use serde_json::Value as Json;

use super::resource::*;
pub use super::resource_routes::render_routes;

/// A Lua string literal.
pub(super) fn lua_str(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn is_lua_name(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with(|c: char| c.is_ascii_digit())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !matches!(
            s,
            "and"
                | "break"
                | "do"
                | "else"
                | "elseif"
                | "end"
                | "false"
                | "for"
                | "function"
                | "if"
                | "in"
                | "local"
                | "nil"
                | "not"
                | "or"
                | "repeat"
                | "return"
                | "then"
                | "true"
                | "until"
                | "while"
        )
}

/// A JSON value as a Lua table literal, indented for readability.
pub(super) fn json_to_lua(v: &Json, depth: usize) -> String {
    let pad = "    ".repeat(depth + 1);
    let end = "    ".repeat(depth);
    match v {
        Json::Null => "nil".into(),
        Json::Bool(b) => b.to_string(),
        Json::Number(n) => n.to_string(),
        Json::String(s) => lua_str(s),
        Json::Array(a) => {
            if a.is_empty() {
                return "{}".into();
            }
            let items: Vec<String> = a
                .iter()
                .map(|x| format!("{pad}{},\n", json_to_lua(x, depth + 1)))
                .collect();
            format!("{{\n{}{end}}}", items.concat())
        }
        Json::Object(o) => {
            if o.is_empty() {
                return "{}".into();
            }
            let items: Vec<String> = o
                .iter()
                .map(|(k, x)| {
                    let key = if is_lua_name(k) {
                        k.clone()
                    } else {
                        format!("[{}]", lua_str(k))
                    };
                    format!("{pad}{key} = {},\n", json_to_lua(x, depth + 1))
                })
                .collect();
            format!("{{\n{}{end}}}", items.concat())
        }
    }
}

pub(super) fn header(name: &str) -> String {
    format!(
        "-- GENERATED from resources/{name}.toml by `ob resource apply`. Do not edit: change the\n-- resource file and run `ob resource apply {name}`. Your code goes in routes.tyl.\n"
    )
}

fn lua_default(d: &toml::Value) -> String {
    match d {
        toml::Value::String(s) => lua_str(s),
        toml::Value::Integer(i) => i.to_string(),
        toml::Value::Float(f) => f.to_string(),
        toml::Value::Boolean(b) => b.to_string(),
        other => lua_str(&other.to_string()),
    }
}

fn constructor(f: &Field) -> &'static str {
    match f.kind {
        Kind::String => "db.text()",
        Kind::Integer => "db.integer()",
        Kind::Real => "db.real()",
        Kind::Boolean => "db.boolean()",
        Kind::Datetime => "db.datetime()",
    }
}

pub fn render_model(r: &Resource) -> String {
    let (class, table) = (r.class(), r.table_name());
    let mut out = header(&r.name);
    if r.store == Store::Mongo {
        out.push_str(&format!(
            "local mongo = require(\"ob:mongo\")\n\nlocal {class} = mongo.default():database():collection({})\n",
            lua_str(&table)
        ));
        for f in r.fields.iter().filter(|f| f.unique) {
            out.push_str(&format!(
                "{class}:create_index({{ {} = 1 }}, {{ unique = true }})\n",
                f.name
            ));
        }
        out.push_str(&format!("\nreturn {class}\n"));
        return out;
    }
    out.push_str(&format!(
        "local db = require(\"ob:db\")\nlocal conn = db.default()\n\nlocal {class} = conn:table({}, {{\n    id = db.integer():primary_key():auto_increment(),\n",
        lua_str(&table)
    ));
    for f in &r.fields {
        let mut line = format!("    {} = {}", f.name, constructor(f));
        if f.required {
            line.push_str(":not_null()");
        }
        if f.unique {
            line.push_str(":unique()");
        }
        if let Some(d) = &f.default {
            line.push_str(&format!(":default({})", lua_default(d)));
        }
        if let Some(t) = &f.references {
            line.push_str(&format!(":references({}, \"id\")", lua_str(t)));
            if let Some(a) = &f.on_delete {
                line.push_str(&format!(":on_delete({})", lua_str(a)));
            }
        }
        out.push_str(&line);
        out.push_str(",\n");
    }
    out.push_str("    created_at = db.datetime():default_now(),\n");
    if r.timestamps {
        out.push_str("    updated_at = db.datetime(),\n");
    }
    out.push_str(&format!("}})\n\nconn:create_tables({class})\n\n"));
    if let Some((f, secs)) = r.expiry() {
        // A table object cannot be given methods, so the model is wrapped: the two new functions,
        // and every other call goes to the table. `os.date("!...")` is UTC in the format the
        // datetime columns hold, so the comparison is textual.
        out.push_str(&format!(
            "-- Rows past their `{n}`. `expired()` is a query you can count or read; `prune_expired()` deletes\n-- them and returns how many went (`ob db prune` calls it for every resource that has one).\nlocal base = {class}\n\nlocal function cutoff()\n    return os.date(\"!%Y-%m-%d %H:%M:%S\")\nend\n\n{class} = setmetatable({{\n    -- `create` fills `{n}` (now plus its `expires_in`) when the caller sends none, so a row made from the model\n    -- expires like one made from the routes.\n    create = function(_, data)\n        data = data or {{}}\n        if data.{n} == nil then\n            data.{n} = os.date(\"!%Y-%m-%d %H:%M:%S\", os.time() + {secs})\n        end\n        return base:create(data)\n    end,\n    expired = function()\n        return base:select():where(\"{n}\", \"<\", cutoff())\n    end,\n    prune_expired = function()\n        return conn:exec(\"DELETE FROM {t} WHERE {n} < ?\", {{ cutoff() }})\n    end,\n}}, {{\n    __index = function(_, key)\n        local member = base[key]\n        if type(member) == \"function\" then\n            return function(_, ...)\n                return member(base, ...)\n            end\n        end\n        return member\n    end,\n}})\n\n",
            n = f.name,
            t = table,
            secs = secs
        ));
    }
    out.push_str(&format!("return {class}\n"));
    out
}

/// What the admin reads: the resource as data (hidden fields included, so the admin can skip them).
pub fn render_meta(r: &Resource) -> String {
    let mut v = serde_json::to_value(r).unwrap_or(Json::Null);
    if let Json::Object(o) = &mut v {
        o.insert("name".into(), Json::String(r.name.clone()));
        o.insert("class".into(), Json::String(r.class()));
        o.insert("table".into(), Json::String(r.table_name()));
        o.insert("path".into(), Json::String(r.url_path()));
        o.insert("per_page".into(), Json::from(r.page_size()));
    }
    format!("{}return {}\n", header(&r.name), json_to_lua(&v, 0))
}

pub fn render_user_routes(r: &Resource) -> String {
    format!(
        "-- Yours: `ob resource apply` never overwrites this file. The CRUD endpoints of the resource\n-- are in routes.generated.tyl; add your own below.\nlocal register = require(\"./routes.generated\")\n\nreturn function(app)\n    register(app)\n\n    -- app:get(\"{}/featured\", function(ctx)\n    --     return ctx:json({{ ok = true }})\n    -- end)\nend\n",
        r.url_path()
    )
}

/// A Lua expression for a value the generated test can send for `f`; a unique field gets a
/// different value every time (`n` counts the payloads).
fn sample(r: &Resource, f: &Field) -> String {
    if let Some(other) = f
        .same
        .as_deref()
        .and_then(|o| r.fields.iter().find(|g| g.name == o))
    {
        return sample(r, other);
    }
    let later = f.after.is_some();
    if let Some(ex) = &f.example {
        return lua_str(ex);
    }
    if f.unique {
        match (f.kind, f.format) {
            (Kind::Integer, _) => return "n".into(),
            (Kind::Real, _) => return "n + 0.5".into(),
            (Kind::Datetime, _) => {
                return "string.format(\"2026-01-01 00:00:%02d\", n % 60)".into();
            }
            (Kind::String, Some(Format::Email)) => {
                return "\"user\" .. n .. \"@example.com\"".into();
            }
            (Kind::String, Some(Format::Url)) => return "\"https://example.com/\" .. n".into(),
            (Kind::String, Some(Format::Uuid)) => {
                return "string.format(\"123e4567-e89b-12d3-a456-%012d\", n)".into();
            }
            (Kind::String, Some(Format::Slug)) => return "\"sample-\" .. n".into(),
            (Kind::String, Some(Format::Phone)) => return "\"+5511\" .. (900000000 + n)".into(),
            (Kind::String, Some(Format::Date)) => {
                return "string.format(\"2026-01-%02d\", n % 28 + 1)".into();
            }
            (Kind::String, Some(Format::Datetime)) => {
                return "string.format(\"2026-01-01T00:00:%02dZ\", n % 60)".into();
            }
            (Kind::String, None) if f.one_of.is_empty() => {
                let pad = f.min_length.unwrap_or(0);
                let tail = f
                    .max_length
                    .map_or(String::new(), |m| format!(":sub(-{m})"));
                return format!("(string.rep(\"x\", {pad}) .. n){tail}");
            }
            _ => {}
        }
    }
    let clamp = |v: f64| -> f64 {
        let v = f.min_value.map_or(v, |m| v.max(m));
        f.max_value.map_or(v, |m| v.min(m))
    };
    match f.kind {
        Kind::Integer => format!("{}", clamp(1.0).ceil())
            .trim_end_matches(".0")
            .to_string(),
        Kind::Real => format!("{}", clamp(1.5)),
        Kind::Boolean => "true".into(),
        Kind::Datetime if later => "\"2026-12-31 00:00:00\"".into(),
        Kind::Datetime => "\"2026-01-01 00:00:00\"".into(),
        Kind::String => {
            if let Some(v) = f.one_of.first() {
                return lua_str(v);
            }
            match f.format {
                Some(Format::Email) => return "\"user@example.com\"".into(),
                Some(Format::Url) => return "\"https://example.com\"".into(),
                Some(Format::Uuid) => return "\"123e4567-e89b-12d3-a456-426614174000\"".into(),
                Some(Format::Slug) => return "\"sample\"".into(),
                Some(Format::Phone) => return "\"+5511912345678\"".into(),
                Some(Format::Date) if later => return "\"2026-12-31\"".into(),
                Some(Format::Date) => return "\"2026-01-01\"".into(),
                Some(Format::Datetime) if later => return "\"2026-12-31T00:00:00Z\"".into(),
                Some(Format::Datetime) => return "\"2026-01-01T00:00:00Z\"".into(),
                None => {}
            }
            let want = f.min_length.unwrap_or(0).max(6) as usize;
            let want = f.max_length.map_or(want, |m| want.min(m as usize)).max(1);
            lua_str(&"sample".chars().cycle().take(want).collect::<String>())
        }
    }
}

pub fn render_test(r: &Resource) -> String {
    let class = r.class();
    let base = r.url_path();
    let key = r.snake();
    let body_fields: Vec<String> = r
        .fields
        .iter()
        .filter(|f| r.scope.as_deref() != Some(f.name.as_str()))
        .filter(|f| f.required || !f.has_default())
        .map(|f| format!("{} = {}", f.name, sample(r, f)))
        .collect();
    let body = "payload()".to_string();
    let payload = format!("{{ {} }}", body_fields.join(", "));
    let mut o = String::new();
    o.push_str("local json = require(\"ob:json\")\nlocal router = require(\"ob:router\")\n\n");
    if r.fields.iter().any(|f| f.references.is_some()) {
        o.push_str(
            "-- The rows this resource points at belong to other resources: this file tests the routes of\n-- this one alone, so SQLite does not check the foreign keys here.\npcall(function()\n    require(\"ob:db\").default():exec(\"PRAGMA foreign_keys = OFF\")\nend)\n\n",
        );
    }
    if let Some(m) = &r.membership {
        let join_col = m
            .via
            .as_ref()
            .map_or(m.parent.as_str(), |v| v.parent.as_str());
        // User 1 may do everything, user 3 only holds a role that reads, user 2 is nobody.
        let top = m
            .roles
            .delete
            .first()
            .or(m.roles.write.first())
            .cloned()
            .unwrap_or_default();
        let viewer = m
            .roles
            .read
            .iter()
            .find(|v| !m.roles.write.contains(v))
            .cloned();
        o.push_str(&format!(
            "-- The join table of the memberships: users 1 and 3 belong to parent 1, user 2 to nothing.\nlocal conn = require(\"ob:db\").default()\nconn:exec(\"CREATE TABLE IF NOT EXISTS {t} (id INTEGER PRIMARY KEY AUTOINCREMENT, {p} INTEGER NOT NULL, user_id INTEGER NOT NULL, role TEXT NOT NULL)\")\nconn:exec(\"INSERT INTO {t} ({p}, user_id, role) VALUES (1, 1, '{top}')\")\n",
            t = m.table,
            p = join_col,
            top = top,
        ));
        if let Some(v) = &viewer {
            o.push_str(&format!(
                "conn:exec(\"INSERT INTO {} ({}, user_id, role) VALUES (1, 3, '{v}')\")\n",
                m.table, join_col
            ));
        }
        if let Some(via) = &m.via {
            o.push_str(&format!(
                "-- The intermediate rows: row 1 of `{t}` belongs to parent 1. The table is the real one when its model\n-- is loaded, so every other required column gets a placeholder value.\nconn:exec(\"CREATE TABLE IF NOT EXISTS {t} (id INTEGER PRIMARY KEY AUTOINCREMENT, {c} INTEGER NOT NULL)\")\ndo\n    local names, values = {{ \"id\", \"{c}\" }}, {{ \"1\", \"1\" }}\n    for _, col in ipairs(conn:query(\"PRAGMA table_info({t})\") or {{}}) do\n        if col.name ~= \"id\" and col.name ~= \"{c}\" and col.notnull == 1 and col.dflt_value == nil then\n            names[#names + 1] = col.name\n            values[#values + 1] = \"'x'\"\n        end\n    end\n    conn:exec(\"INSERT OR REPLACE INTO {t} (\" .. table.concat(names, \", \") .. \") VALUES (\" .. table.concat(values, \", \") .. \")\")\nend\n",
                t = via.table,
                c = via.parent
            ));
        }
        o.push('\n');
    }
    if r.scope.is_some() || r.membership.is_some() {
        o.push_str(
            "-- The signed-in user of the test: the routes only see this user's rows.\nlocal function signed_in(id)\n    return function(ctx, next)\n        ctx.user = { id = id }\n        return next()\n    end\nend\n\nlocal function app(user_id)\n    local a = router.new()\n    a:use(signed_in(user_id or 1))\n    require(\"./routes\")(a)\n    return a\nend\n\n",
        );
    } else {
        o.push_str(
            "local function app()\n    local a = router.new()\n    require(\"./routes\")(a)\n    return a\nend\n\n",
        );
    }
    o.push_str(&format!(
        "local n = 0\n-- A new payload every time: a unique field must not repeat.\nlocal function payload()\n    n = n + 1\n    return {payload}\nend\n\n"
    ));
    o.push_str(&format!(
        "local function request(a, method, path, body, query)\n    return a:handle({{\n        method = method,\n        path = path,\n        query = query,\n        headers = {{ [\"content-type\"] = \"application/json\" }},\n        body = body and json.encode(body) or nil,\n    }})\nend\n\ndescribe(\"{class} resource\", function()\n"
    ));
    let mut tests: Vec<String> = Vec::new();
    if r.has(Action::Create) {
        tests.push(format!(
            "    test(\"creates a {key}\", function()\n        local res = request(app(), \"POST\", {p}, {body})\n        expect(res.status).to_be(201)\n        expect(json.decode(res.body).{key} ~= nil).to_be(true)\n    end)\n",
            p = lua_str(&base)
        ));
        if r.fields.iter().any(|f| f.required && !f.has_default()) {
            tests.push(format!(
                "    test(\"an empty body is a 422 problem document\", function()\n        local res = request(app(), \"POST\", {p}, {{}})\n        expect(res.status).to_be(422)\n        expect(json.decode(res.body).code).to_be(\"validation_failed\")\n    end)\n",
                p = lua_str(&base)
            ));
        }
    }
    if r.has(Action::Create) && r.has(Action::Show) {
        tests.push(format!(
            "    test(\"shows what was created\", function()\n        local a = app()\n        local created = json.decode(request(a, \"POST\", {p}, {body}).body).{key}\n        local id = created.id or created._id\n        local res = request(a, \"GET\", {p} .. \"/\" .. tostring(id))\n        expect(res.status).to_be(200)\n    end)\n",
            p = lua_str(&base)
        ));
    }
    if r.has(Action::Create) && r.has(Action::Index) {
        tests.push(format!(
            "    test(\"lists what was created\", function()\n        local a = app()\n        request(a, \"POST\", {p}, {body})\n        local res = request(a, \"GET\", {p})\n        expect(res.status).to_be(200)\n        expect(json.decode(res.body).total >= 1).to_be(true)\n    end)\n",
            p = lua_str(&base)
        ));
    }
    if r.has(Action::Create) && r.has(Action::Update) {
        tests.push(format!(
            "    test(\"updates a {key}\", function()\n        local a = app()\n        local created = json.decode(request(a, \"POST\", {p}, {body}).body).{key}\n        local id = created.id or created._id\n        local res = request(a, \"PUT\", {p} .. \"/\" .. tostring(id), {body})\n        expect(res.status).to_be(200)\n    end)\n",
            p = lua_str(&base)
        ));
    }
    if r.has(Action::Create) && r.has(Action::Delete) {
        tests.push(format!(
            "    test(\"deletes a {key}\", function()\n        local a = app()\n        local created = json.decode(request(a, \"POST\", {p}, {body}).body).{key}\n        local id = created.id or created._id\n        expect(request(a, \"DELETE\", {p} .. \"/\" .. tostring(id)).status).to_be(200)\n    end)\n",
            p = lua_str(&base)
        ));
    }
    if r.has(Action::Create) && r.has(Action::Index) {
        // Sorting is always on; a filter is tried with the first field whose sample value is plain.
        let plain = r.fields.iter().find(|f| {
            !f.unique
                && !f.hidden
                && r.scope.as_deref() != Some(f.name.as_str())
                && f.format.is_none()
                && matches!(f.kind, Kind::Integer | Kind::Boolean | Kind::String)
        });
        let filter = plain
            .map(|f| {
                format!(
                    "        local filtered = request(a, \"GET\", {p}, nil, {{ {n} = tostring({v}) }})\n        expect(filtered.status).to_be(200)\n        expect(json.decode(filtered.body).total >= 1).to_be(true)\n",
                    p = lua_str(&base),
                    n = f.name,
                    v = sample(r, f)
                )
            })
            .unwrap_or_default();
        tests.push(format!(
            "    test(\"sorts and filters the list\", function()\n        local a = app()\n        request(a, \"POST\", {p}, {body})\n        local sorted = request(a, \"GET\", {p}, nil, {{ sort = \"-created_at,id\", per_page = \"5\" }})\n        expect(sorted.status).to_be(200)\n        expect(json.decode(sorted.body).per_page).to_be(5)\n{filter}    end)\n",
            p = lua_str(&base)
        ));
    }
    if let (Some(m), true) = (&r.membership, r.has(Action::Create) && r.has(Action::Show)) {
        tests.push(format!(
            "    test(\"a {key} of a parent the user does not belong to is a 404, and no session is a 401\", function()\n        local created = json.decode(request(app(1), \"POST\", {p}, {body}).body).{key}\n        local id = created.id or created._id\n        expect(request(app(2), \"GET\", {p} .. \"/\" .. tostring(id)).status).to_be(404)\n        expect(request(app(1), \"GET\", {p} .. \"/\" .. tostring(id)).status).to_be(200)\n        local bare = router.new()\n        require(\"./routes\")(bare)\n        expect(request(bare, \"GET\", {p}).status).to_be(401)\n    end)\n",
            p = lua_str(&base)
        ));
        if m.roles.read.iter().any(|v| !m.roles.write.contains(v)) {
            let mut writes = String::new();
            if r.has(Action::Update) {
                writes.push_str(&format!("        expect(request(app(3), \"PUT\", {p} .. \"/\" .. tostring(id), {body}).status).to_be(403)\n", p = lua_str(&base)));
            }
            if r.has(Action::Delete) {
                writes.push_str(&format!("        expect(request(app(3), \"DELETE\", {p} .. \"/\" .. tostring(id)).status).to_be(403)\n", p = lua_str(&base)));
            }
            tests.push(format!(
                "    test(\"a role that only reads can show a {key} but not create, change or delete one\", function()\n        local created = json.decode(request(app(1), \"POST\", {p}, {body}).body).{key}\n        local id = created.id or created._id\n        expect(request(app(3), \"GET\", {p} .. \"/\" .. tostring(id)).status).to_be(200)\n        expect(request(app(3), \"POST\", {p}, {body}).status).to_be(403)\n{writes}    end)\n",
                p = lua_str(&base)
            ));
        }
        tests.push(format!(
            "    test(\"the list only holds the rows of the parents the user belongs to\", function()\n        request(app(1), \"POST\", {p}, {body})\n        expect(json.decode(request(app(1), \"GET\", {p}).body).total >= 1).to_be(true)\n        expect(json.decode(request(app(2), \"GET\", {p}).body).total).to_be(0)\n    end)\n",
            p = lua_str(&base)
        ));
    }
    if let (Some(s), true) = (&r.scope, r.has(Action::Create) && r.has(Action::Show)) {
        let _ = s;
        tests.push(format!(
            "    test(\"a {key} of another user is a 404, and no session is a 401\", function()\n        local created = json.decode(request(app(1), \"POST\", {p}, {body}).body).{key}\n        local id = created.id or created._id\n        expect(request(app(2), \"GET\", {p} .. \"/\" .. tostring(id)).status).to_be(404)\n        expect(request(app(1), \"GET\", {p} .. \"/\" .. tostring(id)).status).to_be(200)\n        local bare = router.new()\n        require(\"./routes\")(bare)\n        expect(request(bare, \"GET\", {p}).status).to_be(401)\n    end)\n",
            p = lua_str(&base)
        ));
    }
    if r.has(Action::Show) {
        tests.push(format!(
            "    test(\"an unknown {key} is a 404 problem document\", function()\n        local res = request(app(), \"GET\", {p} .. \"/999999\")\n        expect(res.status).to_be(404)\n    end)\n",
            p = lua_str(&base)
        ));
    }
    o.push_str(&tests.join("\n"));
    o.push_str("end)\n");
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resource(toml: &str) -> Resource {
        Resource::parse("post", toml).unwrap()
    }

    #[test]
    fn rules_follow_the_field_declaration() {
        let r = resource(
            "[[fields]]\nname = \"title\"\ntype = \"string\"\nrequired = true\nmin_length = 2\nmax_length = 80\n\n[[fields]]\nname = \"status\"\ntype = \"string\"\none_of = [\"draft\", \"live\"]\n\n[[fields]]\nname = \"mail\"\ntype = \"string\"\nformat = \"email\"\n\n[[fields]]\nname = \"n\"\ntype = \"integer\"\nrequired = true\ndefault = 3\n",
        );
        let routes = render_routes(&r);
        assert!(
            routes.contains("title = \"required|min:2|max:80\""),
            "{routes}"
        );
        assert!(routes.contains("status = \"in:draft,live\""), "{routes}");
        assert!(routes.contains("mail = \"email\""), "{routes}");
        // A required field with a default is not demanded on create; update never demands.
        assert!(routes.contains("n = \"integer\""), "{routes}");
        assert!(
            routes.matches("title = \"min:2|max:80\"").count() == 1,
            "{routes}"
        );
    }

    #[test]
    fn the_new_options_become_rules_messages_and_codes() {
        let r = resource(
            r#"
[[fields]]
name = "qty"
type = "integer"
required = true
min_value = 1
max_value = 10

[[fields]]
name = "site"
type = "string"
format = "url"

[[fields]]
name = "code"
type = "string"
pattern = "[A-Z]{3}|none"
example = "ABC"
messages = { pattern = "Use three capitals", min = "short" }

[[fields]]
name = "start"
type = "string"
format = "date"

[[fields]]
name = "stop"
type = "string"
format = "date"
after = "start"

[[fields]]
name = "pw"
type = "string"

[[fields]]
name = "pw2"
type = "string"
same = "pw"
required_if = { field = "pw", value = "x" }

[[fields]]
name = "ok"
type = "boolean"
"#,
        );
        let routes = render_routes(&r);
        for want in [
            "qty = \"required|integer|min_value:1|max_value:10\"",
            "site = \"url\"",
            "code = \"pattern:[A-Z]{3}\\\\|none\"",
            "stop = \"date|after:start\"",
            "pw2 = \"same:pw|required_if:pw,x\"",
            "ok = \"boolean\"",
            "local data, errs, codes = ctx:validate(",
            "code = { min = \"short\", pattern = \"Use three capitals\" }",
            "codes = codes",
        ] {
            assert!(routes.contains(want), "missing {want}\n{routes}");
        }
        // Update never demands a field, so `required_if` stays out of it.
        assert!(routes.contains("pw2 = \"same:pw\""), "{routes}");
        let tests = render_test(&r);
        assert!(
            tests.contains("code = \"ABC\"") && tests.contains("qty = 1"),
            "{tests}"
        );
        assert!(
            tests.contains("stop = \"2026-12-31\"") && tests.contains("pw2 = "),
            "{tests}"
        );
    }

    #[test]
    fn a_rule_that_does_not_fit_the_field_is_refused_with_the_reason() {
        let bad = |fields: &str, why: &str| {
            let e = Resource::parse("post", fields).unwrap_err().to_string();
            assert!(e.contains(why), "{e}");
        };
        let f = |extra: &str, kind: &str| {
            format!(
                "[[fields]]\nname = \"a\"\ntype = \"{kind}\"\n{extra}\n[[fields]]\nname = \"b\"\ntype = \"string\"\n"
            )
        };
        bad(
            &f("min_value = 1", "string"),
            "min_value and max_value apply to integer",
        );
        bad(
            &f("min_value = 5\nmax_value = 2", "integer"),
            "above max_value",
        );
        bad(&f("pattern = \"[a\"", "string"), "not valid");
        bad(
            &f("pattern = \"a\"\nrequired = true", "string"),
            "needs an example",
        );
        bad(
            &f("pattern = \"a+\"\nexample = \"b\"", "string"),
            "does not match the pattern",
        );
        bad(
            &f("same = \"zzz\"", "string"),
            "not a field of this resource",
        );
        bad(&f("same = \"a\"", "string"), "itself");
        bad(&f("after = \"b\"", "string"), "datetime fields");
        bad(&f("messages = { nope = \"x\" }", "string"), "not a rule");
        bad(&f("format = \"url\"", "integer"), "apply to string fields");
        bad(
            &f("required_if = { field = \"zzz\", value = \"1\" }", "string"),
            "not a field",
        );
    }

    #[test]
    fn a_resource_with_no_actions_gets_no_endpoint_stubs() {
        let r = resource("actions = []\n[[fields]]\nname = \"title\"\ntype = \"string\"\n");
        let routes = render_routes(&r);
        for verb in ["app:get(", "app:post(", "app:put(", "app:delete("] {
            assert!(!routes.contains(verb), "{verb} was written:\n{routes}");
        }
    }

    #[test]
    fn only_the_listed_actions_get_routes() {
        let r = resource(
            "actions = [\"index\", \"show\"]\n[[fields]]\nname = \"title\"\ntype = \"string\"\n",
        );
        let routes = render_routes(&r);
        assert!(routes.contains("app:get(\"/api/v1/posts\"") && routes.contains(":id"));
        assert!(
            !routes.contains("app:post(")
                && !routes.contains("app:put(")
                && !routes.contains("app:delete(")
        );
    }

    #[test]
    fn the_meta_file_carries_what_the_admin_reads() {
        let r = resource(
            "[[fields]]\nname = \"title\"\ntype = \"string\"\nlabel = \"Title\"\n[admin]\nlist = [\"title\"]\nsearch = [\"title\"]\n",
        );
        let meta = render_meta(&r);
        assert!(
            meta.contains("label = \"Title\"") && meta.contains("search = {"),
            "{meta}"
        );
        assert!(
            meta.contains("table = \"posts\"") && meta.contains("per_page = 20"),
            "{meta}"
        );
    }

    #[test]
    fn lua_strings_are_escaped() {
        assert_eq!(lua_str("a\"b\\c\n"), "\"a\\\"b\\\\c\\n\"");
    }
}

#[cfg(test)]
mod clear_tests {
    use super::*;

    #[test]
    fn an_optional_text_field_can_be_cleared_with_an_empty_string() {
        let r = Resource::parse(
            "post",
            "[[fields]]\nname = \"title\"\ntype = \"string\"\nrequired = true\n\n[[fields]]\nname = \"note\"\ntype = \"string\"\n",
        )
        .unwrap();
        let routes = render_routes(&r);
        assert!(routes.contains("if body.note == \"\" then"), "{routes}");
        assert!(
            !routes.contains("body.title"),
            "a required field is never cleared:\n{routes}"
        );
    }
}
