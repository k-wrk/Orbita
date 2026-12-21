//! The CRUD routes a resource turns into (`routes.generated.tyl`).
//!
//! `index` takes `page`, `per_page`, `sort=-deadline,title`, `q=text` (SQL) and `<field>=value` for
//! any field that is not hidden. A resource with a `scope` only shows, changes and deletes the rows of
//! `ctx.user`, and one with `timestamps` refreshes `updated_at` on every update.

use super::resource::*;
use super::resource_render::{header, lua_str};

/// The `ctx:validate` rule of one field. `required` is left out when updating.
fn rule(f: &Field, creating: bool) -> String {
    let mut parts: Vec<String> = Vec::new();
    if f.required && creating && !f.has_default() {
        parts.push("required".into());
    }
    match f.kind {
        Kind::Integer => parts.push("integer".into()),
        Kind::Real => parts.push("number".into()),
        Kind::Boolean => parts.push("boolean".into()),
        Kind::String | Kind::Datetime => {}
    }
    if let Some(fmt) = f.format {
        parts.push(fmt.rule().into());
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
    if let Some(n) = f.min_value {
        parts.push(format!("min_value:{n}"));
    }
    if let Some(n) = f.max_value {
        parts.push(format!("max_value:{n}"));
    }
    if let Some(p) = &f.pattern {
        // `|` separates rules, so a bar inside the regex is written `\|`.
        parts.push(format!("pattern:{}", p.replace('|', "\\|")));
    }
    if let Some(other) = &f.same {
        parts.push(format!("same:{other}"));
    }
    if let Some(other) = &f.after {
        parts.push(format!("after:{other}"));
    }
    if let Some(r) = &f.required_if
        && creating
    {
        parts.push(format!("required_if:{},{}", r.field, r.value));
    }
    parts.join("|")
}

/// The `messages` argument of `ctx:validate`: only the fields that set their own texts.
fn messages_table(fields: &[&Field]) -> String {
    let rows: Vec<String> = fields
        .iter()
        .filter(|f| !f.messages.is_empty())
        .map(|f| {
            let inner: Vec<String> = f
                .messages
                .iter()
                .map(|(k, v)| format!("{k} = {}", lua_str(v)))
                .collect();
            format!("            {} = {{ {} }},\n", f.name, inner.join(", "))
        })
        .collect();
    if rows.is_empty() {
        String::new()
    } else {
        format!(", {{\n{}        }}", rows.concat())
    }
}

/// The Lua `role_of` and `readable_parents` of a membership. With `via` the row points at an intermediate
/// resource (a subtask at its task) and the roles live on that resource's own parent (the project), so both
/// functions go one step up through the `via` table first.
fn membership_functions(m: &Membership) -> String {
    match &m.via {
        None => format!(
            "-- The role of the signed-in user in one parent row, or nil.\nlocal function role_of(ctx, parent_id)\n    local rows = conn:query(\"SELECT role FROM {t} WHERE {p} = ? AND user_id = ?\", {{ parent_id, owner(ctx) }})\n    if rows and rows[1] then\n        return rows[1].role\n    end\n    return nil\nend\n\n-- The parent rows where the user holds a role that may read.\nlocal function readable_parents(ctx)\n    local ids = {{}}\n    for _, row in ipairs(conn:query(\"SELECT {p}, role FROM {t} WHERE user_id = ?\", {{ owner(ctx) }})) do\n        if ROLES.read[row.role] then\n            ids[#ids + 1] = row.{p}\n        end\n    end\n    return ids\nend\n\n",
            p = m.parent,
            t = m.table
        ),
        Some(v) => format!(
            "-- The role of the signed-in user for one `{vt}` row: the role they hold in that row's `{vp}`, or nil.\nlocal function role_of(ctx, parent_id)\n    local up = conn:query(\"SELECT {vp} FROM {vt} WHERE id = ?\", {{ parent_id }})\n    if not (up and up[1]) then\n        return nil\n    end\n    local rows = conn:query(\"SELECT role FROM {t} WHERE {vp} = ? AND user_id = ?\", {{ up[1].{vp}, owner(ctx) }})\n    if rows and rows[1] then\n        return rows[1].role\n    end\n    return nil\nend\n\n-- The `{vt}` rows whose `{vp}` the user may read.\nlocal function readable_parents(ctx)\n    local ids = {{}}\n    local sql = \"SELECT x.id AS id, m.role AS role FROM {vt} x JOIN {t} m ON m.{vp} = x.{vp} WHERE m.user_id = ?\"\n    for _, row in ipairs(conn:query(sql, {{ owner(ctx) }})) do\n        if ROLES.read[row.role] then\n            ids[#ids + 1] = row.id\n        end\n    end\n    return ids\nend\n\n",
            vt = v.table,
            vp = v.parent,
            t = m.table
        ),
    }
}

/// The fields a client may send: excludes the scope (comes from the session),
/// hidden fields (never client-writable by default), readonly fields, and server-managed expiry fields.
/// A row cannot be moved to another parent by an update: that would need a role in both.
fn input_fields(r: &Resource, creating: bool) -> Vec<&Field> {
    let parent = r.membership.as_ref().map(|m| m.parent.as_str());
    r.fields
        .iter()
        .filter(|f| {
            r.scope.as_deref() != Some(f.name.as_str())
                && !f.hidden
                && !f.readonly
                && f.expires_in.is_none()
        })
        .filter(|f| creating || parent != Some(f.name.as_str()))
        .collect()
}

fn rules_table(r: &Resource, creating: bool) -> String {
    input_fields(r, creating)
        .into_iter()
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

/// The value a create stores: what the client sent, or for the server-managed expiry field, now plus its offset.
fn create_expr(f: &Field) -> String {
    match f.expires_in.as_deref().and_then(parse_duration) {
        Some(secs) => format!("later({secs})"),
        None => value_expr(f),
    }
}

/// How a route finds its row and checks the role: `bind` keeps the row in `record`.
fn lookup(r: &Resource, perm: &str, bind: bool) -> String {
    let find = "find(ctx, ctx.params.id)";
    let not_found = "            return not_found(ctx, ctx.params.id)\n        end\n";
    if r.membership.is_none() {
        return if bind {
            format!("        local record = {find}\n        if not record then\n{not_found}")
        } else {
            format!("        if not {find} then\n{not_found}")
        };
    }
    format!(
        "        local record, role = {find}\n        if not record then\n{not_found}        if not ROLES.{perm}[role] then\n            return forbidden(ctx)\n        end\n"
    )
}

fn kind_tag(k: Kind) -> &'static str {
    match k {
        Kind::Integer => "integer",
        Kind::Real => "real",
        Kind::Boolean => "boolean",
        Kind::String | Kind::Datetime => "text",
    }
}

/// The Lua that reads `sort`, `q` and the field filters of the query string and applies them to
/// `query`. SQL builders and Mongo ones share the `where` / `order_by` / `where_or_like` names.
fn index_query(r: &Resource, mongo: bool) -> String {
    let class = r.class();
    let mut o = String::new();
    let filterable: Vec<&Field> = r.fields.iter().filter(|f| !f.hidden).collect();
    let id = if mongo { "_id" } else { "id" };
    if mongo {
        o.push_str("        local filter = {}\n");
        if let Some(s) = &r.scope {
            o.push_str(&format!("        filter.{s} = uid\n"));
        }
        o.push_str("        for name, kind in pairs(FILTERS) do\n            local v = filter_value(kind, ctx.query[name])\n            if v ~= nil then\n                filter[name] = v\n            end\n        end\n");
        o.push_str(&format!("        local query = {class}:where(filter)\n"));
    } else {
        o.push_str(&format!("        local query = {class}:select()\n"));
        if let Some(s) = &r.scope {
            o.push_str(&format!("        query = query:where({{ {s} = uid }})\n"));
        }
        if let Some(m) = &r.membership {
            o.push_str(&format!(
                "        query = query:where_in(\"{}\", readable_parents(ctx))\n",
                m.parent
            ));
        }
        o.push_str("        for name, kind in pairs(FILTERS) do\n            local v = filter_value(kind, ctx.query[name])\n            if v ~= nil then\n                query = query:where({ [name] = v })\n            end\n        end\n");
    }
    let search: Vec<String> = if r.admin.search.is_empty() {
        filterable
            .iter()
            .filter(|f| f.kind == Kind::String)
            .map(|f| lua_str(&f.name))
            .collect()
    } else {
        r.admin
            .search
            .iter()
            .filter(|n| r.field(n).is_none_or(|f| !f.hidden))
            .map(|n| lua_str(n))
            .collect()
    };
    if !search.is_empty() {
        o.push_str(&format!(
            "        local q = ctx.query.q\n        if q ~= nil and q ~= \"\" then\n            query = query:where_or_like({{ {} }}, \"%\" .. q .. \"%\")\n        end\n",
            search.join(", ")
        ));
    }
    o.push_str(&format!(
        "        local ordered = false\n        for part in string.gmatch(ctx.query.sort or \"\", \"[^,]+\") do\n            local desc = part:sub(1, 1) == \"-\"\n            local name = desc and part:sub(2) or part\n            if SORTABLE[name] then\n                query = query:order_by(name, desc and \"desc\" or \"asc\")\n                ordered = true\n            end\n        end\n        if not ordered then\n            query = query:order_by(\"{id}\", \"desc\")\n        end\n"
    ));
    o
}

pub fn render_routes(r: &Resource) -> String {
    let class = r.class();
    let base = r.url_path();
    let key = r.snake();
    let plural = r.table_name();
    let mongo = r.store == Store::Mongo;
    let scoped = r.scope.is_some() || r.membership.is_some();
    let hidden: Vec<&Field> = r.fields.iter().filter(|f| f.hidden).collect();
    let guarded = r.fields.iter().any(|f| f.unique || f.references.is_some());
    let mut o = header(&r.name);
    o.push_str(&format!("local {class} = require(\"./model\")\n\n"));
    o.push_str(
        "local function to_number(v)\n    if v == nil then\n        return nil\n    end\n    return tonumber(v)\nend\n\nlocal function to_bool(v)\n    if v == nil then\n        return nil\n    end\n    return v == true or v == \"true\" or v == \"1\" or v == 1\nend\n\n",
    );
    // What `index` lets a client sort and filter by.
    let mut sortable: Vec<String> =
        vec![if mongo { "_id" } else { "id" }.into(), "created_at".into()];
    if r.timestamps {
        sortable.push("updated_at".into());
    }
    sortable.extend(
        r.fields
            .iter()
            .filter(|f| !f.hidden)
            .map(|f| f.name.clone()),
    );
    o.push_str(&format!(
        "local SORTABLE = {{ {} }}\n",
        sortable
            .iter()
            .map(|n| format!("{n} = true"))
            .collect::<Vec<_>>()
            .join(", ")
    ));
    o.push_str(&format!(
        "local FILTERS = {{ {} }}\n\n",
        r.fields
            .iter()
            .filter(|f| !f.hidden && r.scope.as_deref() != Some(f.name.as_str()))
            .map(|f| format!("{} = \"{}\"", f.name, kind_tag(f.kind)))
            .collect::<Vec<_>>()
            .join(", ")
    ));
    let truthy = if mongo { "true" } else { "1" };
    let falsy = if mongo { "false" } else { "0" };
    o.push_str(&format!(
        "-- A query-string value as the column stores it; nil when it was not sent or is not valid.\nlocal function filter_value(kind, raw)\n    if raw == nil or raw == \"\" then\n        return nil\n    end\n    if kind == \"integer\" or kind == \"real\" then\n        return tonumber(raw)\n    end\n    if kind == \"boolean\" then\n        if raw == \"true\" or raw == \"1\" then\n            return {truthy}\n        end\n        if raw == \"false\" or raw == \"0\" then\n            return {falsy}\n        end\n        return nil\n    end\n    return raw\nend\n\n"
    ));
    if r.expiry().is_some() {
        o.push_str("-- Now plus some seconds, in the format the datetime columns use.\nlocal function later(seconds)\n    return os.date(\"!%Y-%m-%d %H:%M:%S\", os.time() + seconds)\nend\n\n");
    }
    if r.timestamps {
        o.push_str("local function now()\n    return os.date(\"!%Y-%m-%d %H:%M:%S\")\nend\n\n");
    }
    if hidden.is_empty() {
        o.push_str("local function present(record)\n    return record\nend\n\n");
    } else {
        o.push_str("local function present(record)\n    if record == nil then\n        return nil\n    end\n");
        for f in &hidden {
            o.push_str(&format!("    record.{} = nil\n", f.name));
        }
        o.push_str("    return record\nend\n\n");
    }
    if let Some(m) = &r.membership {
        let roles = |list: &[String]| {
            list.iter()
                .map(|v| format!("[{}] = true", lua_str(v)))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let fns = membership_functions(m);
        o.push_str(&format!(
            "-- These rows belong to a `{p}`: what a user may do depends on the role the `{t}` table gives them\n-- there. Someone with no role at all gets a 404, so the existence of a row is not revealed.\nlocal db = require(\"ob:db\")\nlocal conn = db.default()\n\nlocal ROLES = {{\n    read = {{ {rr} }},\n    write = {{ {rw} }},\n    delete = {{ {rd} }},\n}}\n\nlocal function owner(ctx)\n    return ctx.user and tonumber(ctx.user.id)\nend\n\nlocal function unauthorized(ctx)\n    return ctx:problem(401, \"Sign in to use this endpoint\")\nend\n\nlocal function forbidden(ctx)\n    return ctx:problem(403, \"Your role does not allow this\")\nend\n\n{fns}-- The row and the role of the user in its parent; nil when there is no row or no role.\nlocal function find(ctx, id)\n    local record = {class}:find(id)\n    if record == nil then\n        return nil\n    end\n    local role = role_of(ctx, record.{p})\n    if role == nil then\n        return nil\n    end\n    return record, role\nend\n\n",
            p = m.parent,
            t = m.table,
            fns = fns,
            rr = roles(&m.roles.read),
            rw = roles(&m.roles.write),
            rd = roles(&m.roles.delete),
        ));
    } else if let Some(s) = &r.scope {
        o.push_str(&format!(
            "-- This resource belongs to the signed-in user: `{s}` is `ctx.user.id`.\nlocal function owner(ctx)\n    return ctx.user and tonumber(ctx.user.id)\nend\n\nlocal function unauthorized(ctx)\n    return ctx:problem(401, \"Sign in to use this endpoint\")\nend\n\n"
        ));
        let lookup = format!("        return {class}:find(id)\n");
        let guard = format!(
            "    if record ~= nil and tonumber(record.{s}) ~= owner(ctx) then\n        return nil\n    end\n    return record\n"
        );
        if mongo {
            o.push_str(&format!(
                "-- A malformed id is a miss, not an error; a row of another user is a miss too.\nlocal function find(ctx, id)\n    local ok, record = pcall(function()\n{lookup}    end)\n    if not ok then\n        return nil\n    end\n{guard}end\n\n"
            ));
        } else {
            o.push_str(&format!(
                "-- A row of another user is a miss, so its existence is not revealed.\nlocal function find(ctx, id)\n    local record = {class}:find(id)\n{guard}end\n\n"
            ));
        }
    } else if mongo {
        o.push_str(&format!(
            "-- A malformed id is a miss, not an error.\nlocal function find(_, id)\n    local ok, record = pcall(function()\n        return {class}:find(id)\n    end)\n    if ok then\n        return record\n    end\n    return nil\nend\n\n"
        ));
    } else {
        o.push_str(&format!(
            "local function find(_, id)\n    return {class}:find(id)\nend\n\n"
        ));
    }
    o.push_str(&format!(
        "local function not_found(ctx, id)\n    return ctx:problem(404, \"{class} \" .. tostring(id) .. \" not found\")\nend\n\nlocal function invalid(ctx, errs, codes)\n    return ctx:problem(422, \"The request body is invalid\", {{\n        code = \"validation_failed\",\n        errors = errs,\n        codes = codes,\n    }})\nend\n\n"
    ));
    if guarded {
        o.push_str(
            "-- A write that the database refused: a duplicate is a 409, a missing parent row a 422.\nlocal function refused(ctx, err)\n    local message = tostring(err):lower()\n    if message:find(\"unique\", 1, true) or message:find(\"duplicate\", 1, true) then\n        return ctx:problem(409, \"A record with these values already exists\")\n    end\n    if message:find(\"foreign key\", 1, true) then\n        return ctx:problem(422, \"A referenced record does not exist\", { code = \"invalid_reference\" })\n    end\n    error(err)\nend\n\n",
        );
    }
    let uid_check = if scoped {
        "        local uid = owner(ctx)\n        if not uid then\n            return unauthorized(ctx)\n        end\n"
    } else {
        ""
    };
    o.push_str("return function(app)\n");
    let mut blocks: Vec<String> = Vec::new();
    if r.has(Action::Index) {
        let query = index_query(r, mongo);
        blocks.push(format!(
            "    app:get({base_q}, function(ctx)\n{uid_check}        local per_page = math.min(math.max(tonumber(ctx.query.per_page) or {size}, 1), 200)\n        local page = math.max(math.floor(tonumber(ctx.query.page) or 1), 1)\n{query}        local total = query:count()\n        local rows = query:limit(per_page):offset((page - 1) * per_page):all()\n        for i, row in ipairs(rows) do\n            rows[i] = present(row)\n        end\n        return ctx:json({{\n            {plural} = rows,\n            page = page,\n            per_page = per_page,\n            total = total,\n        }})\n    end)\n",
            base_q = lua_str(&base),
            size = r.page_size(),
        ));
    }
    if r.has(Action::Show) {
        blocks.push(format!(
            "    app:get({}, function(ctx)\n{uid_check}{look}        return ctx:json({{ {key} = present(record) }})\n    end)\n",
            lua_str(&format!("{base}/:id")),
            look = lookup(r, "read", true)
        ));
    }
    if r.has(Action::Create) {
        let mut assigns: String = input_fields(r, true)
            .into_iter()
            .map(|f| format!("            {} = {},\n", f.name, create_expr(f)))
            .collect();
        for f in &r.fields {
            if f.expires_in.is_some() {
                assigns.push_str(&format!("            {} = {},\n", f.name, create_expr(f)));
            }
        }
        if let Some(s) = &r.scope {
            assigns.push_str(&format!("            {s} = uid,\n"));
        }
        if r.timestamps {
            assigns.push_str("            updated_at = now(),\n");
        }
        let parent_check = match &r.membership {
            Some(m) => format!(
                "        local role = role_of(ctx, to_number(data.{p}))\n        if role == nil then\n            return ctx:problem(404, \"{p} \" .. tostring(data.{p}) .. \" not found\")\n        end\n        if not ROLES.write[role] then\n            return forbidden(ctx)\n        end\n",
                p = m.parent
            ),
            None => String::new(),
        };
        let create = if guarded {
            format!(
                "        local ok, record = pcall(function()\n            return {class}:create({{\n{assigns}        }})\n        end)\n        if not ok then\n            return refused(ctx, record)\n        end\n"
            )
        } else {
            format!("        local record = {class}:create({{\n{assigns}        }})\n")
        };
        blocks.push(format!(
            "    app:post({}, function(ctx)\n{uid_check}        local data, errs, codes = ctx:validate({{\n{}        }}{})\n        if errs then\n            return invalid(ctx, errs, codes)\n        end\n{parent_check}{create}        return ctx:json({{ {key} = present(record) }}, 201)\n    end)\n",
            lua_str(&base),
            rules_table(r, true),
            messages_table(&input_fields(r, true)),
        ));
    }
    if r.has(Action::Update) {
        // `ctx:validate` skips an empty value, so an empty string needs its own line: it is how a
        // client clears an optional text field.
        let clears: String = input_fields(r, false)
            .into_iter()
            .filter(|f| {
                !f.required
                    && f.one_of.is_empty()
                    && matches!(f.kind, Kind::String | Kind::Datetime)
            })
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
            "        local raw_body = ctx:json_body()\n        local body = type(raw_body) == \"table\" and raw_body or {}\n"
        };
        let sets: String = input_fields(r, false)
            .into_iter()
            .map(|f| {
                format!(
                    "        if data.{n} ~= nil then\n            changes.{n} = {v}\n        end\n",
                    n = f.name,
                    v = value_expr(f)
                )
            })
            .collect();
        let touch = if r.timestamps {
            "            changes.updated_at = now()\n"
        } else {
            ""
        };
        let write = if guarded {
            format!(
                "            local ok, err = pcall(function()\n                {class}:update(ctx.params.id, changes)\n            end)\n            if not ok then\n                return refused(ctx, err)\n            end\n"
            )
        } else {
            format!("            {class}:update(ctx.params.id, changes)\n")
        };
        blocks.push(format!(
            "    app:put({path}, function(ctx)\n{uid_check}{look}        local data, errs, codes = ctx:validate({{\n{rules}        }}{messages})\n        if errs then\n            return invalid(ctx, errs, codes)\n        end\n        local changes = {{}}\n{body_line}{sets}{clears}        if next(changes) ~= nil then\n{touch}{write}        end\n        return ctx:json({{ {key} = present(find(ctx, ctx.params.id)) }})\n    end)\n",
            path = lua_str(&format!("{base}/:id")),
            look = lookup(r, "write", false),
            rules = rules_table(r, false),
            messages = messages_table(&input_fields(r, false)),
        ));
    }
    if r.has(Action::Delete) {
        blocks.push(format!(
            "    app:delete({}, function(ctx)\n{uid_check}{look}        {class}:destroy(ctx.params.id)\n        return ctx:json({{ deleted = true }})\n    end)\n",
            lua_str(&format!("{base}/:id")),
            look = lookup(r, "delete", false)
        ));
    }
    o.push_str(&blocks.join("\n"));
    o.push_str("end\n");
    o
}
