use super::*;

// ============================================================================
// orb:embed (estilo Go //go:embed)
// ============================================================================

pub(super) fn build_embed_module(lua: &Lua, ctx: RuntimeContext) -> LuaResult<Table> {
    let t = lua.create_table()?;

    let embedded = ctx.embedded_files.clone();
    let project_dir = ctx.project_dir.clone();
    t.set(
        "read",
        lua.create_function(move |_, rel_path: String| {
            let norm = rel_path.trim_start_matches("./").replace('\\', "/");
            if let Some(ref map) = embedded {
                let key = format!("__embed__/{norm}");
                if let Some(bytes) = map.get(&key).or_else(|| map.get(&norm)) {
                    return Ok(String::from_utf8_lossy(bytes).to_string());
                }
                return Err(mlua::Error::RuntimeError(format!(
                    "embedded file '{rel_path}' not found in binary"
                )));
            }
            // Development mode: reads directly from the project folder
            let full = project_dir.join(&norm);
            std::fs::read_to_string(&full)
                .map_err(|e| mlua::Error::RuntimeError(format!("embed.read('{rel_path}'): {e}")))
        })?,
    )?;

    let embedded = ctx.embedded_files.clone();
    let project_dir = ctx.project_dir.clone();
    t.set(
        "exists",
        lua.create_function(move |_, rel_path: String| {
            let norm = rel_path.trim_start_matches("./").replace('\\', "/");
            if let Some(ref map) = embedded {
                let key = format!("__embed__/{norm}");
                return Ok(map.contains_key(&key) || map.contains_key(&norm));
            }
            Ok(project_dir.join(&norm).exists())
        })?,
    )?;

    let embedded = ctx.embedded_files.clone();
    t.set(
        "list",
        lua.create_function(move |lua, ()| {
            let list = lua.create_table()?;
            if let Some(ref map) = embedded {
                let mut keys: Vec<&str> = map
                    .keys()
                    .filter_map(|k| k.strip_prefix("__embed__/"))
                    .collect();
                keys.sort();
                for (i, k) in keys.into_iter().enumerate() {
                    list.set(i + 1, k)?;
                }
            }
            Ok(list)
        })?,
    )?;

    Ok(t)
}
