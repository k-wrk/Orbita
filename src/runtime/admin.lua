-- ob:admin (experimental). See src/runtime/admin.rs.
--
--   local admin = require("ob:admin")
--   admin.mount(app, { Items, Notes }, {
--       path  = "/admin",
--       guard = function(ctx) return ctx.user ~= nil and ctx.user.role == "admin" end,
--   })
local html = require("ob:html")
local M = {}

local PAGE_SIZE = 20
local esc = html.escape

local function layout(title, body, base)
    return table.concat({
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>", esc(title), "</title>",
        "<style>body{font:15px system-ui;margin:2rem auto;max-width:60rem;padding:0 1rem}",
        "table{border-collapse:collapse;width:100%}td,th{border-bottom:1px solid #ddd;padding:.4rem;text-align:left}",
        "nav a{margin-right:1rem}label{display:block;margin:.8rem 0 .2rem}input,textarea{width:100%;padding:.4rem}",
        ".danger{color:#b00020}.muted{color:#777}</style></head><body>",
        "<nav><a href=\"", esc(base), "\">Admin</a></nav><h1>", esc(title), "</h1>", body, "</body></html>",
    })
end

local SENSITIVE_COLS = {
    password = true,
    password_hash = true,
    hashed_password = true,
    secret = true,
    api_key = true,
    api_token = true,
    access_token = true,
    refresh_token = true,
}

local function is_hidden(col_name, hidden_set)
    if hidden_set and hidden_set[col_name] ~= nil then
        return hidden_set[col_name]
    end
    return SENSITIVE_COLS[col_name:lower()] == true
end

-- What a form needs to know about a column; nil when the column is not editable.
local function field_for(col, hidden_set, readonly_set)
    if col.auto_increment or col.primary_key then return nil end
    if is_hidden(col.name, hidden_set) then return nil end
    if readonly_set and readonly_set[col.name] then return nil end
    local default = col.default and col.default:upper() or ""
    -- a timestamp the database fills in (`default_now()` is `datetime('now')` on SQLite)
    if default:find("CURRENT_TIMESTAMP", 1, true) or default:find("NOW", 1, true) then return nil end
    local t = col.type:upper()
    local kind = "text"
    if t:find("INT", 1, true) then
        kind = "integer"
    elseif t:find("REAL", 1, true) or t:find("FLOA", 1, true) or t:find("DOUB", 1, true) or t:find("NUMERIC", 1, true) then
        kind = "number"
    elseif col.name:find("body") or col.name:find("description") or col.name:find("content") then
        kind = "textarea"
    end
    return { name = col.name, kind = kind, required = col.not_null and col.default == nil }
end

local function fields_of(model, hidden_set, readonly_set)
    local out = {}
    for _, col in ipairs(model:columns()) do
        local f = field_for(col, hidden_set, readonly_set)
        if f then out[#out + 1] = f end
    end
    return out
end

local function input_html(f, value)
    local v = value == nil and "" or tostring(value)
    local req = f.required and " required" or ""
    if f.kind == "textarea" then
        return "<textarea name=\"" .. esc(f.name) .. "\" rows=\"5\"" .. req .. ">" .. esc(v) .. "</textarea>"
    end
    local type_attr = (f.kind == "integer" or f.kind == "number") and "number" or "text"
    local step = f.kind == "number" and " step=\"any\"" or ""
    return "<input type=\"" .. type_attr .. "\"" .. step .. " name=\"" .. esc(f.name) .. "\" value=\"" .. esc(v) .. "\"" .. req .. ">"
end

-- The form body as the row to store: empty strings become nil (or "" on update for optional text),
-- numbers are validated (finite; integers must be whole), and only owned columns are read.
local function row_from_form(form, fields, is_update)
    local row = {}
    for _, f in ipairs(fields) do
        local raw = form[f.name]
        if raw ~= nil and raw ~= "" then
            if f.kind == "integer" or f.kind == "number" then
                local n = tonumber(raw)
                if n == nil or n ~= n or n == math.huge or n == -math.huge then
                    return nil, f.name .. " must be a number"
                end
                if f.kind == "integer" and math.floor(n) ~= n then
                    return nil, f.name .. " must be an integer"
                end
                row[f.name] = n
            else
                row[f.name] = raw
            end
        elseif f.required then
            return nil, f.name .. " is required"
        elseif is_update and raw == "" and (f.kind == "text" or f.kind == "textarea") then
            row[f.name] = ""
        end
    end
    return row
end

function M.mount(app, models, opts)
    opts = opts or {}
    assert(type(opts.guard) == "function",
        "ob:admin.mount needs a `guard = function(ctx) ... end`: an admin without access control is a data leak")
    local base = (opts.path or "/admin"):gsub("/+$", "")
    local by_name, order = {}, {}
    for _, m in ipairs(models) do
        local name = m:table_name()
        by_name[name] = m
        order[#order + 1] = name
    end

    -- Every admin route runs the guard first; a refusal is a 403 problem document or page.
    local function guarded(handler)
        return function(ctx)
            if not opts.guard(ctx) then
                return ctx:problem(403, "The admin is restricted", { code = "admin_forbidden" })
            end
            return handler(ctx)
        end
    end
    local function model_or_404(ctx)
        local m = by_name[ctx.params.model]
        if not m then return nil, ctx:problem(404, "No such table: " .. tostring(ctx.params.model)) end
        return m
    end
    local function csrf_field(ctx)
        return "<input type=\"hidden\" name=\"_csrf\" value=\"" .. esc(ctx.csrf_token or "") .. "\">"
    end
    local hidden_by_table, readonly_by_table = {}, {}
    local function to_set(list)
        local s = {}
        for _, col in ipairs(list or {}) do s[col] = true end
        return s
    end
    for tbl, cols in pairs(opts.hidden or {}) do hidden_by_table[tbl] = to_set(cols) end
    for tbl, cols in pairs(opts.readonly or {}) do readonly_by_table[tbl] = to_set(cols) end

    local function form_page(ctx, model, name, row, err, action, heading)
        local parts = { err and ("<p class=\"danger\">" .. esc(err) .. "</p>") or "",
            "<form method=\"post\" action=\"", esc(action), "\">", csrf_field(ctx) }
        for _, f in ipairs(fields_of(model, hidden_by_table[name], readonly_by_table[name])) do
            parts[#parts + 1] = "<label>" .. esc(f.name) .. (f.required and " *" or "") .. "</label>"
            parts[#parts + 1] = input_html(f, row and row[f.name])
        end
        parts[#parts + 1] = "<p><button type=\"submit\">Save</button> <a href=\"" .. esc(base .. "/" .. name) .. "\">Cancel</a></p></form>"
        return ctx:html(layout(heading, table.concat(parts), base), err and 422 or 200)
    end

    app:get(base, guarded(function(ctx)
        local rows = { "<table><tr><th>Table</th><th>Rows</th></tr>" }
        for _, name in ipairs(order) do
            rows[#rows + 1] = "<tr><td><a href=\"" .. esc(base .. "/" .. name) .. "\">" .. esc(name) .. "</a></td><td>" ..
                tostring(by_name[name]:count()) .. "</td></tr>"
        end
        rows[#rows + 1] = "</table>"
        return ctx:html(layout("Admin", table.concat(rows), base))
    end))

    app:get(base .. "/:model", guarded(function(ctx)
        local model, resp = model_or_404(ctx)
        if not model then return resp end
        local name = model:table_name()
        local pk = model:primary_key()
        local raw_page = tonumber(ctx.query.page) or 1
        if raw_page ~= raw_page or raw_page == math.huge or raw_page == -math.huge then raw_page = 1 end
        local page = math.max(1, math.floor(raw_page))
        local total = model:count()
        local items = model:select():order_by(pk, "desc"):limit(PAGE_SIZE):offset((page - 1) * PAGE_SIZE):all()
        local cols = {}
        for _, c in ipairs(model:columns()) do
            if not is_hidden(c.name, hidden_by_table[name]) then
                cols[#cols + 1] = c
            end
        end
        local out = { "<p><a href=\"", esc(base .. "/" .. name .. "/new"), "\">New ", esc(name), "</a> <span class=\"muted\">",
            tostring(total), " rows</span></p><table><tr>" }
        for _, c in ipairs(cols) do out[#out + 1] = "<th>" .. esc(c.name) .. "</th>" end
        out[#out + 1] = "<th></th></tr>"
        for _, row in ipairs(items) do
            out[#out + 1] = "<tr>"
            for _, c in ipairs(cols) do
                local v = row[c.name]
                out[#out + 1] = "<td>" .. esc(v == nil and "" or tostring(v)) .. "</td>"
            end
            out[#out + 1] = "<td><a href=\"" .. esc(base .. "/" .. name .. "/" .. tostring(row[pk]) .. "/edit") .. "\">edit</a></td></tr>"
        end
        out[#out + 1] = "</table>"
        if page > 1 then
            out[#out + 1] = "<a href=\"?page=" .. (page - 1) .. "\">&larr; newer</a> "
        end
        if page * PAGE_SIZE < total then
            out[#out + 1] = "<a href=\"?page=" .. (page + 1) .. "\">older &rarr;</a>"
        end
        return ctx:html(layout(name, table.concat(out), base))
    end))

    app:get(base .. "/:model/new", guarded(function(ctx)
        local model, resp = model_or_404(ctx)
        if not model then return resp end
        local name = model:table_name()
        return form_page(ctx, model, name, nil, nil, base .. "/" .. name, "New " .. name)
    end))

    app:post(base .. "/:model", guarded(function(ctx)
        local model, resp = model_or_404(ctx)
        if not model then return resp end
        local name = model:table_name()
        local row, err = row_from_form(ctx:form(), fields_of(model, hidden_by_table[name], readonly_by_table[name]), false)
        if not row then return form_page(ctx, model, name, ctx:form(), err, base .. "/" .. name, "New " .. name) end
        model:create(row)
        return ctx:redirect(base .. "/" .. name)
    end))

    app:get(base .. "/:model/:id/edit", guarded(function(ctx)
        local model, resp = model_or_404(ctx)
        if not model then return resp end
        local name = model:table_name()
        local row = model:find(ctx.params.id)
        if not row then return ctx:problem(404, "No " .. name .. " with id " .. ctx.params.id) end
        local action = base .. "/" .. name .. "/" .. ctx.params.id
        local body = form_page(ctx, model, name, row, nil, action, "Edit " .. name .. " " .. ctx.params.id)
        -- the delete button is a form of its own, so it never shares the edit form's fields (no inline JS for strict CSP)
        local del = "<form method=\"post\" action=\"" .. esc(action .. "/delete") .. "\">" ..
            csrf_field(ctx) .. "<button class=\"danger\" type=\"submit\">Delete</button></form>"
        body.body = body.body:gsub("</body>", function() return del .. "</body>" end)
        return body
    end))

    app:post(base .. "/:model/:id", guarded(function(ctx)
        local model, resp = model_or_404(ctx)
        if not model then return resp end
        local name = model:table_name()
        if not model:find(ctx.params.id) then return ctx:problem(404, "No " .. name .. " with id " .. ctx.params.id) end
        local row, err = row_from_form(ctx:form(), fields_of(model, hidden_by_table[name], readonly_by_table[name]), true)
        if not row then
            return form_page(ctx, model, name, ctx:form(), err, base .. "/" .. name .. "/" .. ctx.params.id, "Edit " .. name)
        end
        model:update(ctx.params.id, row)
        return ctx:redirect(base .. "/" .. name)
    end))

    app:post(base .. "/:model/:id/delete", guarded(function(ctx)
        local model, resp = model_or_404(ctx)
        if not model then return resp end
        model:destroy(ctx.params.id)
        return ctx:redirect(base .. "/" .. model:table_name())
    end))
    return app
end

return M
