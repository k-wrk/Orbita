use super::*;

// ============================================================================
// orb:path
// ============================================================================

pub(super) fn build_path_module(lua: &Lua) -> LuaResult<Table> {
    let t = lua.create_table()?;

    t.set(
        "join",
        lua.create_function(|_, args: MultiValue| {
            let mut pb = PathBuf::new();
            for val in args {
                if let Value::String(s) = val {
                    pb.push(s.to_str()?.as_ref());
                }
            }
            Ok(pb.to_string_lossy().to_string())
        })?,
    )?;

    t.set(
        "dirname",
        lua.create_function(|_, p: String| {
            let parent = Path::new(&p)
                .parent()
                .map(|d| d.to_string_lossy().to_string())
                .unwrap_or_default();
            Ok(parent)
        })?,
    )?;

    t.set(
        "basename",
        lua.create_function(|_, p: String| {
            let name = Path::new(&p)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            Ok(name)
        })?,
    )?;

    t.set(
        "ext",
        lua.create_function(|_, p: String| {
            let ext = Path::new(&p)
                .extension()
                .map(|e| e.to_string_lossy().to_string())
                .unwrap_or_default();
            Ok(ext)
        })?,
    )?;

    Ok(t)
}
