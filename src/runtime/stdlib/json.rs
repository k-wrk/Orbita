use super::*;

// ============================================================================
// orb:json
// ============================================================================

pub(super) fn build_json_module(lua: &Lua) -> LuaResult<Table> {
    let t = lua.create_table()?;

    t.set(
        "encode",
        lua.create_function(|_, val: Value| {
            serde_json::to_string(&val)
                .map_err(|e| mlua::Error::RuntimeError(format!("json.encode: {e}")))
        })?,
    )?;

    t.set(
        "encode_pretty",
        lua.create_function(|_, val: Value| {
            serde_json::to_string_pretty(&val)
                .map_err(|e| mlua::Error::RuntimeError(format!("json.encode_pretty: {e}")))
        })?,
    )?;

    t.set(
        "decode",
        lua.create_function(|lua, raw: mlua::String| {
            let json_val: serde_json::Value = serde_json::from_slice(&raw.as_bytes())
                .map_err(|e| mlua::Error::RuntimeError(format!("json.decode: {e}")))?;
            lua.to_value(&json_val)
        })?,
    )?;

    Ok(t)
}
