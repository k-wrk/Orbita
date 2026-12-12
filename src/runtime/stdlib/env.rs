use super::*;

// ============================================================================
// orb:env
// ============================================================================

pub(super) fn build_env_module(lua: &Lua, ctx: RuntimeContext) -> LuaResult<Table> {
    let t = lua.create_table()?;

    let perms = ctx.permissions.clone();
    let proj_env = ctx.project_dir.clone();
    t.set(
        "get",
        lua.create_function(move |_, key: String| {
            perms
                .check_env(&key)
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            let dotenv = crate::config::load_dotenv_map(&proj_env);
            Ok(crate::config::lookup_env(&key, &dotenv))
        })?,
    )?;

    let perms = ctx.permissions.clone();
    let proj_env_all = ctx.project_dir.clone();
    t.set(
        "all",
        lua.create_function(move |lua, ()| {
            perms
                .check_env("*")
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            let map = lua.create_table()?;
            // `.env` first, then real OS env vars on top (OS always wins)
            for (k, v) in crate::config::load_dotenv_map(&proj_env_all) {
                map.set(k, v)?;
            }
            for (k, v) in std::env::vars() {
                map.set(k, v)?;
            }
            Ok(map)
        })?,
    )?;

    let perms = ctx.permissions.clone();
    t.set(
        "cwd",
        lua.create_function(move |_, ()| {
            let cwd = std::env::current_dir()
                .map_err(|e| mlua::Error::RuntimeError(format!("env.cwd: {e}")))?;
            perms
                .check_read(&cwd)
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            Ok(cwd.to_string_lossy().to_string())
        })?,
    )?;

    Ok(t)
}
