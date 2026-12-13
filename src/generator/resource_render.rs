//! The Lua a resource turns into. Everything named `*.generated.tyl` is rewritten by
//! `ob resource apply`; the other files are written once and belong to the project.

use serde_json::Value as Json;

use super::resource::*;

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
        out.push_str(&line);
        out.push_str(",\n");
    }
    out.push_str(&format!(
        "    created_at = db.datetime():default_now(),\n}})\n\nconn:create_tables({class})\n\nreturn {class}\n"
    ));
    out
}

/// The `ctx:validate` rule of one field. `required` is left out when updating.
fn rule(f: &Field, creating: bool) -> String {
    let mut parts: Vec<String> = Vec::new();
    if f.required && creating && f.default.is_none() {
        parts.push("required".into());
    }
    match f.kind {
        Kind::Integer => parts.push("integer".into()),
        Kind::Real => parts.push("number".into()),
        Kind::Boolean => parts.push("in:true,false".into()),
        Kind::String | Kind::Datetime => {}
    }
    if f.format == Some(Format::Email) {
        parts.push("email".into());
    }
    if let Some(n) = f.min_length {
        parts.push(format!("min:{n}"));
    }
    if let Some(n) = f.max_length {
        parts.push(format!("max:{n}"));
    }
    if !f.one_of.is_empty() {
        parts.push(format!("in:{}", f.one_of.join(",")));
    }
    parts.join("|")
}

fn rules_table(r: &Resource, creating: bool) -> String {
    r.fields
        .iter()
        .map(|f| {
            let rule = rule(f, creating);
            // A field with no rule would be dropped by `ctx:validate`, so it gets an empty one.
            format!("            {} = {},\n", f.name, lua_str(&rule))
        })
        .collect()
}

/// `data.<field>` converted from the string `ctx:validate` returns to the field's type.
fn value_expr(f: &Field) -> String {
    match f.kind {
        Kind::Integer | Kind::Real => format!("to_number(data.{})", f.name),
        Kind::Boolean => format!("to_bool(data.{})", f.name),
        Kind::String | Kind::Datetime => format!("data.{}", f.name),
    }
}

pub fn render_routes(r: &Resource) -> String {
    let class = r.class();
    let base = r.url_path();
    let key = r.snake();
    let plural = r.table_name();
    let mongo = r.store == Store::Mongo;
    let hidden: Vec<&Field> = r.fields.iter().filter(|f| f.hidden).collect();
    let uniques = r.fields.iter().any(|f| f.unique);
    let mut o = header(&r.name);
    o.push_str(&format!("local {class} = require(\"./model\")\n\n"));
    o.push_str(
        "local function to_number(v)\n    if v == nil then\n        return nil\n    end\n    return tonumber(v)\nend\n\nlocal function to_bool(v)\n    if v == nil then\n        return nil\n    end\n    return v == \"true\"\nend\n\n",
    );
    if hidden.is_empty() {
        o.push_str("local function present(record)\n    return record\nend\n\n");
    } else {
        o.push_str("local function present(record)\n    if record == nil then\n        return nil\n    end\n");
        for f in &hidden {
            o.push_str(&format!("    record.{} = nil\n", f.name));
        }
        o.push_str("    return record\nend\n\n");
    }
    if mongo {
        o.push_str(&format!(
            "-- A malformed id is a miss, not an error.\nlocal function find(id)\n    local ok, record = pcall(function()\n        return {class}:find(id)\n    end)\n    if ok then\n        return record\n    end\n    return nil\nend\n\n"
        ));
    } else {
        o.push_str(&format!(
            "local function find(id)\n    return {class}:find(id)\nend\n\n"
        ));
    }
    o.push_str(&format!(
        "local function not_found(ctx, id)\n    return ctx:problem(404, \"{class} \" .. tostring(id) .. \" not found\")\nend\n\nlocal function invalid(ctx, errs)\n    return ctx:problem(422, \"The request body is invalid\", {{\n        code = \"validation_failed\",\n        errors = errs,\n    }})\nend\n\nreturn function(app)\n"
    ));
    let mut blocks: Vec<String> = Vec::new();
    if r.has(Action::Index) {
        let (rows, total) = if mongo {
            (
                format!(
                    "{class}:where({{}}):order_by(\"_id\", \"desc\"):limit(per_page):offset((page - 1) * per_page):all()"
                ),
                format!("{class}:count()"),
            )
        } else {
            (
                format!(
                    "{class}:select():order_by(\"id\", \"desc\"):limit(per_page):offset((page - 1) * per_page):all()"
                ),
                format!("{class}:select():count()"),
            )
        };
        blocks.push(format!(
            "    app:get({base_q}, function(ctx)\n        local per_page = math.min(math.max(tonumber(ctx.query.per_page) or {size}, 1), 200)\n        local page = math.max(math.floor(tonumber(ctx.query.page) or 1), 1)\n        local rows = {rows}\n        for i, row in ipairs(rows) do\n            rows[i] = present(row)\n        end\n        return ctx:json({{\n            {plural} = rows,\n            page = page,\n            per_page = per_page,\n            total = {total},\n        }})\n    end)\n",
            base_q = lua_str(&base),
            size = r.page_size(),
        ));
    }
    if r.has(Action::Show) {
        blocks.push(format!(
            "    app:get({}, function(ctx)\n        local record = find(ctx.params.id)\n        if not record then\n            return not_found(ctx, ctx.params.id)\n        end\n        return ctx:json({{ {key} = present(record) }})\n    end)\n",
            lua_str(&format!("{base}/:id"))
        ));
    }
    if r.has(Action::Create) {
        let assigns: String = r
            .fields
            .iter()
            .map(|f| format!("            {} = {},\n", f.name, value_expr(f)))
            .collect();
        let create = if uniques {
            format!(
                "        local ok, record = pcall(function()\n            return {class}:create({{\n{assigns}        }})\n        end)\n        if not ok then\n            local message = tostring(record):lower()\n            if message:find(\"unique\", 1, true) or message:find(\"duplicate\", 1, true) then\n                return ctx:problem(409, \"A {key} with these values already exists\")\n            end\n            error(record)\n        end\n"
            )
        } else {
            format!("        local record = {class}:create({{\n{assigns}        }})\n")
        };
        blocks.push(format!(
            "    app:post({}, function(ctx)\n        local data, errs = ctx:validate({{\n{}        }})\n        if errs then\n            return invalid(ctx, errs)\n        end\n{create}        return ctx:json({{ {key} = present(record) }}, 201)\n    end)\n",
            lua_str(&base),
            rules_table(r, true),
        ));
    }
    if r.has(Action::Update) {
        // `ctx:validate` skips an empty value, so an empty string needs its own line: it is how a
        // client clears an optional text field.
        let clears: String = r
            .fields
            .iter()
            .filter(|f| !f.required && matches!(f.kind, Kind::String | Kind::Datetime))
            .map(|f| {
                format!(
                    "        if body.{n} == \"\" then\n            changes.{n} = \"\"\n        end\n",
                    n = f.name
                )
            })
            .collect();
        let body_line = if clears.is_empty() {
            ""
        } else {
            "        local body = ctx:json_body() or {}\n"
        };
        let sets: String = r
            .fields
            .iter()
            .map(|f| {
                format!(
                    "        if data.{n} ~= nil then\n            changes.{n} = {v}\n        end\n",
                    n = f.name,
                    v = value_expr(f)
                )
            })
            .collect();
        blocks.push(format!(
            "    app:put({path}, function(ctx)\n        if not find(ctx.params.id) then\n            return not_found(ctx, ctx.params.id)\n        end\n        local data, errs = ctx:validate({{\n{rules}        }})\n        if errs then\n            return invalid(ctx, errs)\n        end\n        local changes = {{}}\n{body_line}{sets}{clears}        if next(changes) ~= nil then\n            {class}:update(ctx.params.id, changes)\n        end\n        return ctx:json({{ {key} = present(find(ctx.params.id)) }})\n    end)\n",
            path = lua_str(&format!("{base}/:id")),
            rules = rules_table(r, false),
        ));
    }
    if r.has(Action::Delete) {
        blocks.push(format!(
            "    app:delete({}, function(ctx)\n        if not find(ctx.params.id) then\n            return not_found(ctx, ctx.params.id)\n        end\n        {class}:destroy(ctx.params.id)\n        return ctx:json({{ deleted = true }})\n    end)\n",
            lua_str(&format!("{base}/:id"))
        ));
    }
    o.push_str(&blocks.join("\n"));
    o.push_str("end\n");
    o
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
fn sample(f: &Field) -> String {
    if f.unique {
        match f.kind {
            Kind::Integer => return "n".into(),
            Kind::Real => return "n + 0.5".into(),
            Kind::Datetime => return "string.format(\"2026-01-01 00:00:%02d\", n % 60)".into(),
            Kind::String if f.format == Some(Format::Email) => {
                return "\"user\" .. n .. \"@example.com\"".into();
            }
            Kind::String if f.one_of.is_empty() => {
                let pad = f.min_length.unwrap_or(0);
                let tail = f
                    .max_length
                    .map_or(String::new(), |m| format!(":sub(-{m})"));
                return format!("(string.rep(\"x\", {pad}) .. n){tail}");
            }
            _ => {}
        }
    }
    match f.kind {
        Kind::Integer => "1".into(),
        Kind::Real => "1.5".into(),
        Kind::Boolean => "true".into(),
        Kind::Datetime => "\"2026-01-01 00:00:00\"".into(),
        Kind::String => {
            if let Some(v) = f.one_of.first() {
                return lua_str(v);
            }
            if f.format == Some(Format::Email) {
                return "\"user@example.com\"".into();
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
        .filter(|f| f.required || f.default.is_none())
        .map(|f| format!("{} = {}", f.name, sample(f)))
        .collect();
    let body = "payload()".to_string();
    let payload = format!("{{ {} }}", body_fields.join(", "));
    let mut o = String::new();
    o.push_str(
        "local json = require(\"ob:json\")\nlocal router = require(\"ob:router\")\n\nlocal function app()\n    local a = router.new()\n    require(\"./routes\")(a)\n    return a\nend\n\n",
    );
    o.push_str(&format!(
        "local n = 0\n-- A new payload every time: a unique field must not repeat.\nlocal function payload()\n    n = n + 1\n    return {payload}\nend\n\n"
    ));
    o.push_str(&format!(
        "local function request(a, method, path, body)\n    return a:handle({{\n        method = method,\n        path = path,\n        headers = {{ [\"content-type\"] = \"application/json\" }},\n        body = body and json.encode(body) or nil,\n    }})\nend\n\ndescribe(\"{class} resource\", function()\n"
    ));
    let mut tests: Vec<String> = Vec::new();
    if r.has(Action::Create) {
        tests.push(format!(
            "    test(\"creates a {key}\", function()\n        local res = request(app(), \"POST\", {p}, {body})\n        expect(res.status).to_be(201)\n        expect(json.decode(res.body).{key} ~= nil).to_be(true)\n    end)\n",
            p = lua_str(&base)
        ));
        if r.fields.iter().any(|f| f.required && f.default.is_none()) {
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
