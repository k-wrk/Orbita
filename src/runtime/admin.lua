-- ob:admin — generated admin interface over SQL, MongoDB, or custom data sources.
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

local function to_set(list)
    local s = {}
    for _, col in ipairs(list or {}) do s[col] = true end
    return s
end

local function is_hidden(f, hidden_set)
    local fname = type(f) == "table" and f.name or tostring(f)
    if hidden_set and hidden_set[fname] ~= nil then return hidden_set[fname] end
    if type(f) == "table" and f.hidden then return true end
    return SENSITIVE_COLS[fname:lower()] == true
end

local function is_readonly(f, readonly_set)
    if readonly_set and readonly_set[f.name] ~= nil then return readonly_set[f.name] end
    return f.readonly == true
end

local function editable_fields(source, hidden_set, readonly_set)
    local out = {}
    for _, f in ipairs(source:fields()) do
        if not f.auto_increment and not f.primary_key and not f.auto_timestamp
            and not is_hidden(f, hidden_set) and not is_readonly(f, readonly_set)
        then
            out[#out + 1] = f
        end
    end
    return out
end

local function list_fields(source, res, hidden_set)
    local all = source:fields()
    local by_name = {}
    for _, f in ipairs(all) do by_name[f.name] = f end
    if res and res.list and #res.list > 0 then
        local out = {}
        for _, col_name in ipairs(res.list) do
            local f = by_name[col_name]
            if f and not is_hidden(f, hidden_set) then out[#out + 1] = f end
        end
        if #out > 0 then return out end
    end
    local out = {}
    for _, f in ipairs(all) do
        if not is_hidden(f, hidden_set) then out[#out + 1] = f end
    end
    return out
end

local function search_fields_of(source, res, hidden_set)
    local all = source:fields()
    local by_name = {}
    for _, f in ipairs(all) do by_name[f.name] = f end
    local out = {}
    if res and res.search and #res.search > 0 then
        for _, col_name in ipairs(res.search) do
            local f = by_name[col_name]
            if f and not is_hidden(f, hidden_set) then out[#out + 1] = col_name end
        end
        return out
    end
    for _, f in ipairs(all) do
        if (f.kind == "text" or f.kind == "textarea") and not is_hidden(f, hidden_set) then
            out[#out + 1] = f.name
        end
    end
    return out
end

local function input_html(f, value, fk_options)
    local v = value == nil and "" or tostring(value)
    local req = f.required and " required" or ""
    if fk_options and #fk_options <= 100 then
        local parts = { "<select name=\"" .. esc(f.name) .. "\"" .. req .. ">" }
        if not f.required then parts[#parts + 1] = "<option value=\"\">—</option>" end
        for _, opt in ipairs(fk_options) do
            local sel = (opt.id == v) and " selected" or ""
            parts[#parts + 1] = "<option value=\"" .. esc(opt.id) .. "\"" .. sel .. ">" .. esc(opt.label) .. "</option>"
        end
        parts[#parts + 1] = "</select>"
        return table.concat(parts)
    end
    if f.one_of and #f.one_of > 0 then
        local parts = { "<select name=\"" .. esc(f.name) .. "\"" .. req .. ">" }
        if not f.required then parts[#parts + 1] = "<option value=\"\">—</option>" end
        for _, choice in ipairs(f.one_of) do
            local sel = (tostring(choice) == v) and " selected" or ""
            parts[#parts + 1] = "<option value=\"" .. esc(choice) .. "\"" .. sel .. ">" .. esc(choice) .. "</option>"
        end
        parts[#parts + 1] = "</select>"
        return table.concat(parts)
    end
    if f.kind == "boolean" then
        local t_sel = (v == "true" or v == "1") and " selected" or ""
        local f_sel = (v == "false" or v == "0") and " selected" or ""
        return "<select name=\"" .. esc(f.name) .. "\"" .. req .. ">"
            .. "<option value=\"\">—</option>"
            .. "<option value=\"1\"" .. t_sel .. ">true</option>"
            .. "<option value=\"0\"" .. f_sel .. ">false</option></select>"
    end
    if f.kind == "textarea" or f.kind == "json" then
        return "<textarea name=\"" .. esc(f.name) .. "\" rows=\"5\"" .. req .. ">" .. esc(v) .. "</textarea>"
    end
    local type_attr = (f.kind == "integer" or f.kind == "number") and "number" or "text"
    local step = f.kind == "number" and " step=\"any\"" or ""
    return "<input type=\"" .. type_attr .. "\"" .. step .. " name=\"" .. esc(f.name) .. "\" value=\"" .. esc(v) .. "\"" .. req .. ">"
end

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
            elseif f.kind == "boolean" then
                row[f.name] = (raw == "1" or raw == "true") and 1 or 0
            else
                row[f.name] = raw
            end
        elseif f.required then
            return nil, f.name .. " is required"
        elseif is_update and raw == "" and (f.kind == "text" or f.kind == "textarea" or f.kind == "json") then
            row[f.name] = ""
        end
    end
    return row
end

local function mount_queue_routes(app, base, guarded, render_layout, csrf_field)
    local queue = require("ob:queue")

    app:get(base .. "/queue", guarded(function(ctx)
        local ok, stats = pcall(function() return queue.stats("default") end)
        stats = (ok and type(stats) == "table") and stats or {}
        local ok_f, failed = pcall(function() return queue.failed(50) end)
        failed = (ok_f and type(failed) == "table") and failed or {}

        local parts = {
            "<div class=\"orb-stats\">",
            "<div class=\"orb-stat\"><div class=\"orb-stat-label\">Waiting</div><div class=\"orb-stat-val\">", tostring(stats.waiting or 0), "</div></div>",
            "<div class=\"orb-stat\"><div class=\"orb-stat-label\">Running</div><div class=\"orb-stat-val\">", tostring(stats.running or 0), "</div></div>",
            "<div class=\"orb-stat\"><div class=\"orb-stat-label\">Failed</div><div class=\"orb-stat-val\">", tostring(stats.failed or #failed), "</div></div>",
            "<div class=\"orb-stat\"><div class=\"orb-stat-label\">Done</div><div class=\"orb-stat-val\">", tostring(stats.done or 0), "</div></div>",
            "</div>",
            "<div class=\"orb-toolbar\"><div class=\"orb-filters\">",
            "<form method=\"post\" action=\"", esc(base .. "/queue/pause"), "\">", csrf_field(ctx), "<button class=\"orb-btn\" type=\"submit\">Pause default</button></form>",
            "<form method=\"post\" action=\"", esc(base .. "/queue/resume"), "\">", csrf_field(ctx), "<button class=\"orb-btn\" type=\"submit\">Resume default</button></form>",
            "<form method=\"post\" action=\"", esc(base .. "/queue/retry"), "\">", csrf_field(ctx), "<button class=\"orb-btn orb-btn-primary\" type=\"submit\">Retry all failed</button></form>",
            "<form method=\"post\" action=\"", esc(base .. "/queue/discard"), "\">", csrf_field(ctx), "<button class=\"orb-btn orb-btn-danger\" type=\"submit\">Discard all failed</button></form>",
            "</div></div>",
            "<h2>Failed jobs</h2>",
        }
        if #failed == 0 then
            parts[#parts + 1] = "<p class=\"muted\">No failed jobs.</p>"
        else
            parts[#parts + 1] = "<table class=\"orb-table\"><tr><th>ID</th><th>Job</th><th>Queue</th><th>Error</th></tr>"
            for _, job in ipairs(failed) do
                parts[#parts + 1] = "<tr><td>" .. esc(tostring(job.id or "")) .. "</td><td>"
                    .. esc(tostring(job.name or "")) .. "</td><td>"
                    .. esc(tostring(job.queue or "default")) .. "</td><td class=\"danger\">"
                    .. esc(tostring(job.last_error or job.error or "")) .. "</td></tr>"
            end
            parts[#parts + 1] = "</table>"
        end
        return ctx:html(render_layout("Queue", table.concat(parts)))
    end))

    app:post(base .. "/queue/retry", guarded(function(ctx)
        pcall(function() queue.retry_all() end)
        return ctx:redirect(base .. "/queue")
    end))
    app:post(base .. "/queue/discard", guarded(function(ctx)
        pcall(function() queue.flush() end)
        return ctx:redirect(base .. "/queue")
    end))
    app:post(base .. "/queue/pause", guarded(function(ctx)
        pcall(function() queue.pause("default") end)
        return ctx:redirect(base .. "/queue")
    end))
    app:post(base .. "/queue/resume", guarded(function(ctx)
        pcall(function() queue.resume("default") end)
        return ctx:redirect(base .. "/queue")
    end))
end

function M.mount(app, models, opts)
    opts = opts or {}
    assert(type(opts.guard) == "function",
        "ob:admin.mount needs a `guard = function(ctx) ... end`: an admin without access control is a data leak")

    local sources_mod = M.sources
    local cfg = M._config and M._config() or { theme = "auto", accent = "", title = "", queue_enabled = false }
    local resources_by_name = M._resources and M._resources() or {}

    local base = (opts.path or "/admin"):gsub("/+$", "")
    local theme = opts.theme or cfg.theme or "auto"
    local brand_title = opts.title or (cfg.title ~= "" and cfg.title or "Admin")
    local accent = opts.accent or cfg.accent or ""
    local show_queue = (opts.queue ~= false) and (opts.queue == true or cfg.queue_enabled == true)

    local by_name, order = {}, {}
    for _, m in ipairs(models) do
        local src = sources_mod.wrap(m, resources_by_name)
        local name = src:name()
        by_name[name] = src
        order[#order + 1] = name
    end

    local hidden_by_table, readonly_by_table = {}, {}
    for tbl, cols in pairs(opts.hidden or {}) do hidden_by_table[tbl] = to_set(cols) end
    for tbl, cols in pairs(opts.readonly or {}) do readonly_by_table[tbl] = to_set(cols) end

    local css_href = base .. "/assets/admin.css"
    local accent_attr = (accent ~= "" and accent:match("^[#%w%(%)%.,%s%-]+$"))
        and (" style=\"--orb-accent:" .. esc(accent) .. "\"") or ""

    local function render_layout(title, body)
        local nav = {
            "<nav class=\"orb-nav\"><a class=\"orb-brand\" href=\"", esc(base), "\">", esc(brand_title), "</a>",
        }
        for _, name in ipairs(order) do
            nav[#nav + 1] = "<a href=\"" .. esc(base .. "/" .. name) .. "\">" .. esc(by_name[name]:label()) .. "</a>"
        end
        if show_queue then
            nav[#nav + 1] = "<a href=\"" .. esc(base .. "/queue") .. "\">Queue</a>"
        end
        nav[#nav + 1] = "</nav>"
        return table.concat({
            "<!doctype html><html data-theme=\"", esc(theme), "\"", accent_attr, "><head><meta charset=\"utf-8\">",
            "<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">",
            "<title>", esc(title), " — ", esc(brand_title), "</title>",
            "<link rel=\"stylesheet\" href=\"", esc(css_href), "\"></head><body>",
            "<div class=\"orb-shell\">", table.concat(nav), "<h1>", esc(title), "</h1>", body, "</div></body></html>",
        })
    end

    -- Static embedded stylesheet (offline, cached with ETag, zero external CDN requests).
    app:get(css_href, function(ctx)
        local css = M._css and M._css() or ""
        local etag = M._css_etag and M._css_etag() or "\"v1\""
        if ctx.headers and ctx.headers["if-none-match"] == etag then
            return {
                __orb_response = true,
                status = 304,
                headers = { ["ETag"] = etag, ["Cache-Control"] = "public, max-age=3600" },
                body = "",
            }
        end
        return {
            __orb_response = true,
            status = 200,
            headers = {
                ["Content-Type"] = "text/css; charset=utf-8",
                ["Cache-Control"] = "public, max-age=3600",
                ["ETag"] = etag,
            },
            body = css,
        }
    end)

    local function guarded(handler)
        return function(ctx)
            if not opts.guard(ctx) then
                return ctx:problem(403, "The admin is restricted", { code = "admin_forbidden" })
            end
            -- Defense-in-depth CSRF check on mutations when the host app did not mount router.csrf().
            if opts.csrf ~= false and ctx.method == "POST" and ctx.csrf_token == nil and ctx.headers then
                local sfs = ctx.headers["sec-fetch-site"]
                if sfs and sfs ~= "" and sfs ~= "same-origin" and sfs ~= "none" then
                    return ctx:problem(403, "Cross-site admin POST rejected", { code = "csrf_rejected" })
                end
                local origin = ctx.headers["origin"]
                local host = ctx.headers["host"]
                if origin and origin ~= "" and host and host ~= "" then
                    local origin_host = origin:match("^https?://([^/]+)")
                    if origin_host ~= host then
                        return ctx:problem(403, "Cross-origin admin POST rejected", { code = "csrf_rejected" })
                    end
                end
            end
            return handler(ctx)
        end
    end

    local function source_or_404(ctx)
        local s = by_name[ctx.params.model]
        if not s then return nil, ctx:problem(404, "No such table: " .. tostring(ctx.params.model)) end
        return s
    end

    local function csrf_field(ctx)
        return "<input type=\"hidden\" name=\"_csrf\" value=\"" .. esc(ctx.csrf_token or "") .. "\">"
    end

    local function fk_lookup_maps(fields)
        local maps = {}
        for _, f in ipairs(fields) do
            if f.references and by_name[f.references] then
                local opts_list = by_name[f.references]:options(101, hidden_by_table[f.references])
                local labels = {}
                for _, o in ipairs(opts_list) do labels[o.id] = o.label end
                maps[f.name] = { options = opts_list, labels = labels }
            end
        end
        return maps
    end

    local function form_page(ctx, source, name, row, err, action, heading)
        local fields = editable_fields(source, hidden_by_table[name], readonly_by_table[name])
        local fk_maps = fk_lookup_maps(fields)
        local parts = {
            err and ("<p class=\"danger\">" .. esc(err) .. "</p>") or "",
            "<div class=\"orb-card\"><form class=\"orb-form\" method=\"post\" action=\"", esc(action), "\">",
            csrf_field(ctx),
        }
        for _, f in ipairs(fields) do
            parts[#parts + 1] = "<label>" .. esc(f.name) .. (f.required and " *" or "") .. "</label>"
            local fk = fk_maps[f.name]
            parts[#parts + 1] = input_html(f, row and row[f.name], fk and fk.options or nil)
        end
        -- Show readonly columns as non-editable text on edit pages.
        if row then
            for _, f in ipairs(source:fields()) do
                if is_readonly(f, readonly_by_table[name]) and not f.primary_key and not is_hidden(f, hidden_by_table[name]) then
                    parts[#parts + 1] = "<label>" .. esc(f.name) .. " <span class=\"muted\">(readonly)</span></label>"
                    parts[#parts + 1] = "<div class=\"orb-readonly\">" .. esc(row[f.name] == nil and "" or tostring(row[f.name])) .. "</div>"
                end
            end
        end
        parts[#parts + 1] = "<div class=\"orb-actions\"><button class=\"orb-btn orb-btn-primary\" type=\"submit\">Save</button> <a class=\"orb-btn\" href=\"" .. esc(base .. "/" .. name) .. "\">Cancel</a></div></form></div>"
        return ctx:html(render_layout(heading, table.concat(parts)), err and 422 or 200)
    end

    if show_queue then
        mount_queue_routes(app, base, guarded, render_layout, csrf_field)
    end

    app:get(base, guarded(function(ctx)
        local rows = { "<table class=\"orb-table\"><tr><th>Table</th><th>Rows</th></tr>" }
        for _, name in ipairs(order) do
            local s = by_name[name]
            rows[#rows + 1] = "<tr><td><a href=\"" .. esc(base .. "/" .. name) .. "\">" .. esc(s:label()) .. "</a></td><td>"
                .. tostring(s:count()) .. "</td></tr>"
        end
        rows[#rows + 1] = "</table>"
        return ctx:html(render_layout(brand_title, table.concat(rows)))
    end))

    app:get(base .. "/:model", guarded(function(ctx)
        local source, resp = source_or_404(ctx)
        if not source then return resp end
        local name = source:name()
        local pk = source:primary_key()
        local res = resources_by_name[name]
        local per_page = (opts.per_page and opts.per_page[name]) or (res and res.per_page) or PAGE_SIZE
        local raw_page = tonumber(ctx.query.page) or 1
        if raw_page ~= raw_page or raw_page == math.huge or raw_page == -math.huge then raw_page = 1 end
        local page = math.max(1, math.floor(raw_page))

        local q_text = ctx.query.q or ""
        local cols = list_fields(source, res, hidden_by_table[name])
        local visible_cols = {}
        for _, c in ipairs(cols) do visible_cols[c.name] = true end
        local raw_sort = ctx.query.sort or (res and res.order and res.order ~= "" and res.order) or ("-" .. pk)
        local sort_col = raw_sort:gsub("^%-", "")
        local sort = (visible_cols[sort_col] or sort_col == pk) and raw_sort or ("-" .. pk)
        local active_filters = {}
        if res and res.filters then
            for _, fname in ipairs(res.filters) do
                if not is_hidden(fname, hidden_by_table[name]) then
                    local v = ctx.query["filter_" .. fname] or ctx.query[fname]
                    if v ~= nil and v ~= "" then active_filters[fname] = v end
                end
            end
        end

        local list_opts = {
            page = page,
            per_page = per_page,
            sort = sort,
            q = q_text,
            search_fields = search_fields_of(source, res, hidden_by_table[name]),
            filters = active_filters,
        }
        local total = source:count(list_opts)
        local items = source:list(list_opts)
        local fk_maps = fk_lookup_maps(cols)

        local out = {
            "<div class=\"orb-toolbar\"><div><a class=\"orb-btn orb-btn-primary\" href=\"",
            esc(base .. "/" .. name .. "/new"), "\">New ", esc(name), "</a> <span class=\"muted\">",
            tostring(total), " rows</span></div>",
            "<form class=\"orb-filters\" method=\"get\" action=\"", esc(base .. "/" .. name), "\">",
            "<input type=\"search\" name=\"q\" placeholder=\"Search...\" value=\"", esc(q_text), "\">",
        }
        if res and res.filters then
            for _, fname in ipairs(res.filters) do
                out[#out + 1] = "<input type=\"text\" name=\"filter_" .. esc(fname) .. "\" placeholder=\""
                    .. esc(fname) .. "\" value=\"" .. esc(active_filters[fname] or "") .. "\">"
            end
        end
        out[#out + 1] = "<button class=\"orb-btn\" type=\"submit\">Filter</button></form></div>"

        out[#out + 1] = "<table class=\"orb-table\"><tr>"
        for _, c in ipairs(cols) do
            local next_sort = (sort == c.name) and ("-" .. c.name) or c.name
            out[#out + 1] = "<th><a href=\"?sort=" .. esc(next_sort) .. "\">" .. esc(c.name) .. "</a></th>"
        end
        out[#out + 1] = "<th></th></tr>"
        for _, row in ipairs(items) do
            out[#out + 1] = "<tr>"
            for _, c in ipairs(cols) do
                local v = row[c.name]
                local text = v == nil and "" or tostring(v)
                local fk = fk_maps[c.name]
                if fk and text ~= "" and fk.labels[text] then
                    text = fk.labels[text]
                end
                out[#out + 1] = "<td>" .. esc(text) .. "</td>"
            end
            out[#out + 1] = "<td><a href=\"" .. esc(base .. "/" .. name .. "/" .. tostring(row[pk]) .. "/edit") .. "\">edit</a></td></tr>"
        end
        out[#out + 1] = "</table><div class=\"orb-pager\">"
        if page > 1 then
            out[#out + 1] = "<a class=\"orb-btn\" href=\"?page=" .. (page - 1) .. "&sort=" .. esc(sort) .. "\">&larr; newer</a>"
        end
        if page * per_page < total then
            out[#out + 1] = "<a class=\"orb-btn\" href=\"?page=" .. (page + 1) .. "&sort=" .. esc(sort) .. "\">older &rarr;</a>"
        end
        out[#out + 1] = "</div>"
        return ctx:html(render_layout(source:label(), table.concat(out)))
    end))

    app:get(base .. "/:model/new", guarded(function(ctx)
        local source, resp = source_or_404(ctx)
        if not source then return resp end
        local name = source:name()
        return form_page(ctx, source, name, nil, nil, base .. "/" .. name, "New " .. name)
    end))

    app:post(base .. "/:model", guarded(function(ctx)
        local source, resp = source_or_404(ctx)
        if not source then return resp end
        local name = source:name()
        local fields = editable_fields(source, hidden_by_table[name], readonly_by_table[name])
        local row, err = row_from_form(ctx:form(), fields, false)
        if not row then
            return form_page(ctx, source, name, ctx:form(), err, base .. "/" .. name, "New " .. name)
        end
        source:create(row)
        return ctx:redirect(base .. "/" .. name)
    end))

    app:get(base .. "/:model/:id/edit", guarded(function(ctx)
        local source, resp = source_or_404(ctx)
        if not source then return resp end
        local name = source:name()
        local row = source:get(ctx.params.id)
        if not row then return ctx:problem(404, "No " .. name .. " with id " .. ctx.params.id) end
        local action = base .. "/" .. name .. "/" .. ctx.params.id
        local body = form_page(ctx, source, name, row, nil, action, "Edit " .. name .. " " .. ctx.params.id)
        local del = "<form method=\"post\" action=\"" .. esc(action .. "/delete") .. "\">"
            .. csrf_field(ctx) .. "<button class=\"orb-btn orb-btn-danger\" type=\"submit\">Delete</button></form>"
        body.body = body.body:gsub("</div></body>", function() return del .. "</div></body>" end)
        return body
    end))

    app:post(base .. "/:model/:id", guarded(function(ctx)
        local source, resp = source_or_404(ctx)
        if not source then return resp end
        local name = source:name()
        if not source:get(ctx.params.id) then
            return ctx:problem(404, "No " .. name .. " with id " .. ctx.params.id)
        end
        local fields = editable_fields(source, hidden_by_table[name], readonly_by_table[name])
        local row, err = row_from_form(ctx:form(), fields, true)
        if not row then
            return form_page(ctx, source, name, ctx:form(), err, base .. "/" .. name .. "/" .. ctx.params.id, "Edit " .. name)
        end
        source:update(ctx.params.id, row)
        return ctx:redirect(base .. "/" .. name)
    end))

    app:post(base .. "/:model/:id/delete", guarded(function(ctx)
        local source, resp = source_or_404(ctx)
        if not source then return resp end
        source:delete(ctx.params.id)
        return ctx:redirect(base .. "/" .. source:name())
    end))

    return app
end

return M
