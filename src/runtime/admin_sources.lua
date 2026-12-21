-- ob:admin data-source interface (A-01, A-03).
--
-- A data source exposes:
--   name()                       -> string (URL segment / table name)
--   label()                      -> string (human heading)
--   primary_key()                -> string ("id" or "_id")
--   fields()                     -> array of { name, kind, required, primary_key, auto_increment, default, hidden, readonly, one_of, references }
--   list(opts)                   -> array of rows ({ page, per_page, sort, q, search_fields, filters })
--   count(opts)                  -> integer
--   get(id)                      -> row | nil
--   create(row)                  -> row
--   update(id, row)              -> row | nil
--   delete(id)                   -> boolean
--   options(limit)               -> array of { id, label } (used by foreign-key selectors)

local json = require("ob:json")
local S = {}

local function row_label(row, pk, hidden_set)
    for _, k in ipairs({ "name", "title", "email", "slug", "label" }) do
        if not (hidden_set and hidden_set[k]) and row[k] ~= nil and tostring(row[k]) ~= "" then
            return tostring(row[k])
        end
    end
    return tostring(row[pk])
end

local function infer_sql_kind(col)
    local t = (col.type or "TEXT"):upper()
    if t:find("INT", 1, true) then
        return "integer"
    elseif t:find("REAL", 1, true) or t:find("FLOA", 1, true) or t:find("DOUB", 1, true) or t:find("NUMERIC", 1, true) then
        return "number"
    elseif col.name:find("body") or col.name:find("description") or col.name:find("content") then
        return "textarea"
    end
    return "text"
end

local function is_auto_timestamp(col)
    local def = col.default and tostring(col.default):upper() or ""
    return def:find("CURRENT_TIMESTAMP", 1, true) ~= nil or def:find("NOW", 1, true) ~= nil
end

local function merge_resource_meta(fields, res)
    if not res or not res.fields then return fields end
    local by_res = {}
    for _, rf in ipairs(res.fields) do by_res[rf.name] = rf end
    for _, f in ipairs(fields) do
        local rf = by_res[f.name]
        if rf then
            if rf.hidden then f.hidden = true end
            if rf.readonly then f.readonly = true end
            if rf.one_of and #rf.one_of > 0 then f.one_of = rf.one_of end
            if rf.references and rf.references ~= "" then f.references = rf.references end
            if rf.kind == "boolean" then f.kind = "boolean" end
        end
    end
    return fields
end

--- Wraps an `ob:db` table model as an admin data source.
function S.from_sql(model, res)
    local name = model:table_name()
    local pk = model:primary_key()

    local function build_query(opts)
        local q = model:select()
        if opts and opts.filters then
            for k, v in pairs(opts.filters) do
                if v ~= nil and v ~= "" then
                    q = q:where({ [k] = v })
                end
            end
        end
        if opts and opts.q and opts.q ~= "" and opts.search_fields and #opts.search_fields > 0 then
            q = q:where_or_like(opts.search_fields, "%" .. opts.q .. "%")
        end
        return q
    end

    return {
        kind = "sql",
        name = function() return name end,
        label = function() return (res and res.label and res.label ~= "") and res.label or name end,
        primary_key = function() return pk end,
        fields = function()
            local out = {}
            for _, col in ipairs(model:columns()) do
                local ref_tbl = nil
                if type(col.references) == "table" then
                    ref_tbl = col.references.table or col.references[1]
                elseif type(col.references) == "string" then
                    ref_tbl = col.references
                end
                out[#out + 1] = {
                    name = col.name,
                    kind = infer_sql_kind(col),
                    required = col.not_null and col.default == nil,
                    primary_key = col.primary_key == true,
                    auto_increment = col.auto_increment == true,
                    auto_timestamp = is_auto_timestamp(col),
                    default = col.default,
                    references = ref_tbl,
                }
            end
            return merge_resource_meta(out, res)
        end,
        list = function(_, opts)
            opts = opts or {}
            local q = build_query(opts)
            local sort = opts.sort or ("-" .. pk)
            local desc = sort:sub(1, 1) == "-"
            local col = desc and sort:sub(2) or sort
            if col == "" then col = pk end
            q = q:order_by(col, desc and "desc" or "asc")
            local per_page = opts.per_page or 20
            local page = opts.page or 1
            return q:limit(per_page):offset((page - 1) * per_page):all()
        end,
        count = function(_, opts)
            if opts and ((opts.filters and next(opts.filters) ~= nil) or (opts.q and opts.q ~= "")) then
                return #build_query(opts):all()
            end
            return model:count()
        end,
        get = function(_, id) return model:find(id) end,
        create = function(_, row) return model:create(row) end,
        update = function(_, id, row) return model:update(id, row) end,
        delete = function(_, id) return model:destroy(id) end,
        options = function(_, limit, hidden_set)
            local rows = model:select():order_by(pk, "asc"):limit(limit or 101):all()
            local out = {}
            for _, r in ipairs(rows) do
                out[#out + 1] = { id = tostring(r[pk]), label = row_label(r, pk, hidden_set) }
            end
            return out
        end,
    }
end

--- Wraps an `ob:mongo` collection as an admin data source (A-03).
function S.from_mongo(coll, res, explicit_name)
    local name = explicit_name or (coll.name and coll:name()) or (res and res.table) or "collection"
    local pk = "_id"

    local function build_filter(opts)
        local f = {}
        if opts and opts.filters then
            for k, v in pairs(opts.filters) do
                if v ~= nil and v ~= "" then f[k] = v end
            end
        end
        return f
    end

    local function normalize_doc_out(doc)
        if not doc then return nil end
        local out = {}
        for k, v in pairs(doc) do
            if type(v) == "table" then
                out[k] = json.encode(v)
            else
                out[k] = v
            end
        end
        return out
    end

    local function normalize_doc_in(row, field_list)
        local kinds = {}
        for _, f in ipairs(field_list) do kinds[f.name] = f.kind end
        local out = {}
        for k, v in pairs(row) do
            if kinds[k] == "json" and type(v) == "string" and v ~= "" then
                local ok, decoded = pcall(json.decode, v)
                if ok then out[k] = decoded else out[k] = v end
            else
                out[k] = v
            end
        end
        return out
    end

    local source
    source = {
        kind = "mongo",
        name = function() return name end,
        label = function() return (res and res.label and res.label ~= "") and res.label or name end,
        primary_key = function() return pk end,
        fields = function()
            local out = {
                { name = "_id", kind = "text", primary_key = true, readonly = true },
            }
            local seen = { _id = true }
            if res and res.fields then
                for _, rf in ipairs(res.fields) do
                    seen[rf.name] = true
                    local k = rf.kind == "real" and "number" or (rf.kind == "string" and "text" or rf.kind)
                    out[#out + 1] = {
                        name = rf.name,
                        kind = k,
                        required = rf.required == true,
                        hidden = rf.hidden == true,
                        readonly = rf.readonly == true,
                        one_of = rf.one_of,
                        references = rf.references,
                    }
                end
            end
            -- Sample one document to discover undeclared fields (nested tables edited as JSON).
            local ok, sample = pcall(function() return coll:find_one({}) end)
            if ok and type(sample) == "table" then
                local extra = {}
                for k, v in pairs(sample) do
                    if not seen[k] then
                        extra[#extra + 1] = { k = k, v = v }
                    end
                end
                table.sort(extra, function(a, b) return a.k < b.k end)
                for _, item in ipairs(extra) do
                    local kind = type(item.v) == "table" and "json"
                        or (type(item.v) == "number" and "number" or "text")
                    out[#out + 1] = { name = item.k, kind = kind }
                end
            end
            return out
        end,
        list = function(_, opts)
            opts = opts or {}
            local filter = build_filter(opts)
            local q = coll:where(filter)
            local sort = opts.sort or ("-" .. pk)
            local desc = sort:sub(1, 1) == "-"
            local col = desc and sort:sub(2) or sort
            if col == "" then col = pk end
            q = q:order_by(col, desc and "desc" or "asc")
            local per_page = opts.per_page or 20
            local page = opts.page or 1
            local docs = q:limit(per_page):offset((page - 1) * per_page):all()
            local out = {}
            for i, d in ipairs(docs) do out[i] = normalize_doc_out(d) end
            return out
        end,
        count = function(_, opts)
            return coll:count(build_filter(opts))
        end,
        get = function(_, id)
            return normalize_doc_out(coll:find(id))
        end,
        create = function(_, row)
            return coll:create(normalize_doc_in(row, source:fields()))
        end,
        update = function(_, id, row)
            return coll:update(id, normalize_doc_in(row, source:fields()))
        end,
        delete = function(_, id)
            return coll:destroy(id)
        end,
        options = function(_, limit, hidden_set)
            local docs = coll:where({}):limit(limit or 101):all()
            local out = {}
            for _, d in ipairs(docs) do
                out[#out + 1] = { id = tostring(d[pk]), label = row_label(d, pk, hidden_set) }
            end
            return out
        end,
    }
    return source
end

--- Fake in-memory data source (proves the interface is store-agnostic and aids testing).
function S.from_memory(spec)
    local name = assert(spec.name, "memory source needs a name")
    local pk = spec.primary_key or "id"
    local rows = {}
    local next_id = 1
    for _, r in ipairs(spec.rows or {}) do
        local copy = {}
        for k, v in pairs(r) do copy[k] = v end
        if copy[pk] == nil then copy[pk] = next_id; next_id = next_id + 1 end
        if type(copy[pk]) == "number" and copy[pk] >= next_id then next_id = copy[pk] + 1 end
        rows[#rows + 1] = copy
    end

    local function matches(row, opts)
        if not opts then return true end
        if opts.filters then
            for k, v in pairs(opts.filters) do
                if v ~= nil and v ~= "" and tostring(row[k]) ~= tostring(v) then
                    return false
                end
            end
        end
        if opts.q and opts.q ~= "" and opts.search_fields and #opts.search_fields > 0 then
            local needle = opts.q:lower()
            local hit = false
            for _, col in ipairs(opts.search_fields) do
                if row[col] ~= nil and tostring(row[col]):lower():find(needle, 1, true) then
                    hit = true; break
                end
            end
            if not hit then return false end
        end
        return true
    end

    return {
        kind = "memory",
        name = function() return name end,
        label = function() return spec.label or name end,
        primary_key = function() return pk end,
        fields = function() return spec.fields or {} end,
        list = function(_, opts)
            opts = opts or {}
            local filtered = {}
            for _, r in ipairs(rows) do
                if matches(r, opts) then filtered[#filtered + 1] = r end
            end
            local sort = opts.sort or ("-" .. pk)
            local desc = sort:sub(1, 1) == "-"
            local col = desc and sort:sub(2) or sort
            table.sort(filtered, function(a, b)
                local av, bv = a[col], b[col]
                if av == bv then return false end
                if av == nil then return not desc end
                if bv == nil then return desc end
                if desc then return av > bv else return av < bv end
            end)
            local per_page = opts.per_page or 20
            local page = opts.page or 1
            local start_i = (page - 1) * per_page + 1
            local out = {}
            for i = start_i, math.min(#filtered, start_i + per_page - 1) do
                out[#out + 1] = filtered[i]
            end
            return out
        end,
        count = function(_, opts)
            local n = 0
            for _, r in ipairs(rows) do if matches(r, opts) then n = n + 1 end end
            return n
        end,
        get = function(_, id)
            for _, r in ipairs(rows) do
                if tostring(r[pk]) == tostring(id) then return r end
            end
            return nil
        end,
        create = function(_, row)
            local copy = {}
            for k, v in pairs(row) do copy[k] = v end
            if copy[pk] == nil then copy[pk] = next_id; next_id = next_id + 1 end
            rows[#rows + 1] = copy
            return copy
        end,
        update = function(_, id, changes)
            for _, r in ipairs(rows) do
                if tostring(r[pk]) == tostring(id) then
                    for k, v in pairs(changes) do r[k] = v end
                    return r
                end
            end
            return nil
        end,
        delete = function(_, id)
            for i, r in ipairs(rows) do
                if tostring(r[pk]) == tostring(id) then
                    table.remove(rows, i)
                    return true
                end
            end
            return false
        end,
        options = function(_, limit, hidden_set)
            local out = {}
            for i = 1, math.min(#rows, limit or 101) do
                out[#out + 1] = { id = tostring(rows[i][pk]), label = row_label(rows[i], pk, hidden_set) }
            end
            return out
        end,
    }
end

--- Auto-detects an `ob:db` table, `ob:mongo` collection, or custom data source.
function S.wrap(item, resources_by_name)
    if type(item) == "table" and type(item.list) == "function" and type(item.fields) == "function" then
        return item
    end
    local ok_tbl, tbl_name = pcall(function() return item:table_name() end)
    if ok_tbl and type(tbl_name) == "string" then
        return S.from_sql(item, resources_by_name and resources_by_name[tbl_name])
    end
    local ok_col, col_name = pcall(function() return item:name() end)
    if ok_col and type(col_name) == "string" then
        return S.from_mongo(item, resources_by_name and resources_by_name[col_name], col_name)
    end
    error("ob:admin: unsupported model/source passed to admin.mount")
end

return S
