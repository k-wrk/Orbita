-- Makes `error({ code = ..., message = ... })` readable when nothing catches it.
-- The runtime turns an uncaught error value into text with `tostring`, and a plain table prints as
-- `table: 0x...`. A table that has no metatable gets one with a `__tostring` that lists its fields.
-- Strings and tables that already have a metatable are thrown as they are.
local raw_error = error
local setmetatable, getmetatable, type, tostring = setmetatable, getmetatable, type, tostring
local sort, concat, format = table.sort, table.concat, string.format

local function scalar(v)
  if type(v) == "string" then
    return format("%q", v)
  end
  if type(v) == "table" then
    return "{...}"
  end
  return tostring(v)
end

local function describe(t)
  local keys = {}
  for k in pairs(t) do
    keys[#keys + 1] = k
  end
  sort(keys, function(a, b)
    return tostring(a) < tostring(b)
  end)
  local message = t.message
  local parts = {}
  for _, k in ipairs(keys) do
    if not (message ~= nil and k == "message" and type(message) == "string") then
      parts[#parts + 1] = format("%s=%s", tostring(k), scalar(t[k]))
    end
  end
  if type(message) == "string" then
    if #parts == 0 then
      return message
    end
    return format("%s (%s)", message, concat(parts, ", "))
  end
  return "{" .. concat(parts, ", ") .. "}"
end

local meta = { __tostring = describe }

-- Written as plain calls (never `return raw_error(...)`) so the frame count stays the same and the
-- `level` of a string error still points at the caller of `error`.
function error(value, level)
  if type(value) == "table" and getmetatable(value) == nil then
    setmetatable(value, meta)
    raw_error(value)
    return
  end
  level = level or 1
  if level > 0 then
    level = level + 1
  end
  raw_error(value, level)
  return
end
