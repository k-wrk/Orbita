use super::*;

// ============================================================================
// ob:config (config.toml + ENV)
// ============================================================================

pub(super) fn build_config_module(lua: &Lua, ctx: RuntimeContext) -> LuaResult<Table> {
    let t = lua.create_table()?;

    let proj = ctx.project_dir.clone();
    t.set(
        "app",
        lua.create_function(move |lua, ()| {
            let cfg = crate::config::AppConfig::load(&proj);
            let out = lua.create_table()?;
            out.set("env", cfg.app.env)?;
            out.set("url", cfg.app.url)?;
            out.set("locale", cfg.app.locale)?;
            out.set("timezone", cfg.app.timezone)?;
            Ok(out)
        })?,
    )?;

    let proj = ctx.project_dir.clone();
    t.set(
        "env",
        lua.create_function(move |_, ()| Ok(crate::config::AppConfig::load(&proj).app.env))?,
    )?;

    let proj = ctx.project_dir.clone();
    t.set(
        "is_prod",
        lua.create_function(move |_, ()| Ok(crate::config::AppConfig::load(&proj).is_prod()))?,
    )?;

    let proj = ctx.project_dir.clone();
    t.set(
        "server",
        lua.create_function(move |lua, ()| {
            let cfg = crate::config::AppConfig::load(&proj);
            let out = lua.create_table()?;
            out.set("host", cfg.server.host)?;
            out.set("port", cfg.server.port)?;
            Ok(out)
        })?,
    )?;

    let proj = ctx.project_dir.clone();
    t.set(
        "database",
        lua.create_function(move |lua, ()| {
            let cfg = crate::config::AppConfig::load(&proj);
            let out = lua.create_table()?;
            out.set("path", cfg.database.path.clone())?;
            out.set("url", cfg.database.path)?;
            Ok(out)
        })?,
    )?;

    let proj = ctx.project_dir.clone();
    t.set(
        "cache",
        lua.create_function(move |lua, ()| {
            let cfg = crate::config::AppConfig::load(&proj);
            let out = lua.create_table()?;
            out.set("driver", cfg.cache.driver)?;
            out.set("path", cfg.cache.path)?;
            out.set("url", cfg.cache.url)?;
            out.set("max_entries", cfg.cache.max_entries)?;
            Ok(out)
        })?,
    )?;

    let proj = ctx.project_dir.clone();
    t.set(
        "mail",
        lua.create_function(move |lua, ()| {
            let cfg = crate::config::AppConfig::load(&proj);
            let out = lua.create_table()?;
            out.set("driver", cfg.mail.driver)?;
            out.set("host", cfg.mail.host)?;
            out.set("port", cfg.mail.port)?;
            out.set("user", cfg.mail.user)?;
            out.set("from", cfg.mail.from)?;
            Ok(out)
        })?,
    )?;

    let proj = ctx.project_dir.clone();
    t.set(
        "storage",
        lua.create_function(move |lua, ()| {
            let cfg = crate::config::AppConfig::load(&proj);
            let out = lua.create_table()?;
            out.set("driver", cfg.storage.driver)?;
            out.set("root", cfg.storage.root)?;
            out.set("bucket", cfg.storage.bucket)?;
            out.set("region", cfg.storage.region)?;
            Ok(out)
        })?,
    )?;

    let proj = ctx.project_dir.clone();
    t.set(
        "log",
        lua.create_function(move |lua, ()| {
            let cfg = crate::config::AppConfig::load(&proj);
            let out = lua.create_table()?;
            out.set("level", cfg.log.level)?;
            out.set("format", cfg.log.format)?;
            Ok(out)
        })?,
    )?;

    let proj = ctx.project_dir.clone();
    t.set(
        "get",
        lua.create_function(move |lua, (key, default): (String, Option<Value>)| {
            let merged = crate::config::AppConfig::load_merged_toml(&proj);
            let mut cur: &toml::Value = &merged;
            for part in key.split('.') {
                match cur.get(part) {
                    Some(next) => cur = next,
                    None => return Ok(default.unwrap_or(Value::Nil)),
                }
            }
            let json_val = serde_json::to_value(cur)
                .map_err(|e| mlua::Error::RuntimeError(format!("ob:config: {e}")))?;
            lua.to_value(&json_val)
        })?,
    )?;

    let proj = ctx.project_dir.clone();
    t.set(
        "all",
        lua.create_function(move |lua, ()| {
            let merged = crate::config::AppConfig::load_merged_toml(&proj);
            let json_val = serde_json::to_value(merged)
                .map_err(|e| mlua::Error::RuntimeError(format!("ob:config: {e}")))?;
            lua.to_value(&json_val)
        })?,
    )?;

    Ok(t)
}
