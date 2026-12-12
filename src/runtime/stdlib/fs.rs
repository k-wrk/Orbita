use super::*;

// ============================================================================
// orb:fs
// ============================================================================

pub(super) fn build_fs_module(lua: &Lua, ctx: RuntimeContext) -> LuaResult<Table> {
    let t = lua.create_table()?;

    let perms = ctx.permissions.clone();
    t.set(
        "read_file",
        lua.create_function(move |_, path: String| {
            let p = Path::new(&path);
            perms
                .check_read(p)
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            std::fs::read_to_string(p)
                .map_err(|e| mlua::Error::RuntimeError(format!("fs.read_file('{path}'): {e}")))
        })?,
    )?;

    let perms = ctx.permissions.clone();
    t.set(
        "write_file",
        lua.create_function(move |_, (path, content): (String, String)| {
            let p = Path::new(&path);
            perms
                .check_write(p)
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            if let Some(parent) = p.parent()
                && !parent.as_os_str().is_empty()
            {
                let _ = std::fs::create_dir_all(parent);
            }
            std::fs::write(p, content)
                .map_err(|e| mlua::Error::RuntimeError(format!("fs.write_file('{path}'): {e}")))
        })?,
    )?;

    let perms = ctx.permissions.clone();
    t.set(
        "exists",
        lua.create_function(move |_, path: String| {
            let p = Path::new(&path);
            perms
                .check_read(p)
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            Ok(p.exists())
        })?,
    )?;

    let perms = ctx.permissions.clone();
    t.set(
        "read_dir",
        lua.create_function(move |lua, path: String| {
            let p = Path::new(&path);
            perms
                .check_read(p)
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            let entries = std::fs::read_dir(p)
                .map_err(|e| mlua::Error::RuntimeError(format!("fs.read_dir('{path}'): {e}")))?;
            let list = lua.create_table()?;
            let mut idx = 1usize;
            for entry in entries.flatten() {
                list.set(idx, entry.file_name().to_string_lossy().to_string())?;
                idx += 1;
            }
            Ok(list)
        })?,
    )?;

    let perms = ctx.permissions.clone();
    t.set(
        "mkdir",
        lua.create_function(move |_, path: String| {
            let p = Path::new(&path);
            perms
                .check_write(p)
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            std::fs::create_dir_all(p)
                .map_err(|e| mlua::Error::RuntimeError(format!("fs.mkdir('{path}'): {e}")))
        })?,
    )?;

    let perms = ctx.permissions.clone();
    t.set(
        "remove",
        lua.create_function(move |_, path: String| {
            let p = Path::new(&path);
            perms
                .check_write(p)
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            if p.is_dir() {
                std::fs::remove_dir_all(p)
            } else {
                std::fs::remove_file(p)
            }
            .map_err(|e| mlua::Error::RuntimeError(format!("fs.remove('{path}'): {e}")))
        })?,
    )?;

    let perms = ctx.permissions.clone();
    t.set(
        "stat",
        lua.create_function(move |lua, path: String| {
            let p = Path::new(&path);
            perms
                .check_read(p)
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            let meta = std::fs::metadata(p)
                .map_err(|e| mlua::Error::RuntimeError(format!("fs.stat('{path}'): {e}")))?;
            let info = lua.create_table()?;
            info.set("size", meta.len())?;
            info.set("is_file", meta.is_file())?;
            info.set("is_dir", meta.is_dir())?;
            Ok(info)
        })?,
    )?;

    Ok(t)
}
