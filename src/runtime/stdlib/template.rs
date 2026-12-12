use super::*;

pub(super) struct TemplateBytecodeCache {
    pub(super) funcs: HashMap<String, mlua::RegistryKey>,
}

pub(super) fn get_or_init_template_helpers(
    lua: &Lua,
    ctx: Option<&RuntimeContext>,
) -> LuaResult<Table> {
    const REG_KEY: &str = "__orb_tpl_helpers_mt";
    if let Ok(mt) = lua.named_registry_value::<Table>(REG_KEY) {
        return Ok(mt);
    }

    let helpers = lua.create_table_with_capacity(0, 6)?;
    let globals_mt = lua.create_table_with_capacity(0, 1)?;
    globals_mt.raw_set("__index", lua.globals())?;
    helpers.set_metatable(Some(globals_mt));

    if let Some(runtime_ctx) = ctx {
        let ctx_asset = runtime_ctx.clone();
        helpers.raw_set(
            "asset",
            lua.create_function(move |_, path: String| {
                Ok(crate::runtime::cache::resolve_asset_url(&ctx_asset, &path))
            })?,
        )?;
    }

    // Zero-alloc fast path: if string contains no HTML special chars, return original Lua string!
    helpers.raw_set(
        "__escape",
        lua.create_function(|lua, val: Value| match val {
            Value::Nil => Ok(Value::String(lua.create_string("")?)),
            Value::Boolean(b) => Ok(Value::String(lua.create_string(if b {
                "true"
            } else {
                "false"
            })?)),
            Value::Integer(n) => Ok(Value::String(lua.create_string(n.to_string())?)),
            Value::Number(f) => Ok(Value::String(lua.create_string(f.to_string())?)),
            Value::String(s) => {
                let bytes = s.as_bytes();
                let needs_escape = bytes
                    .iter()
                    .any(|&b| matches!(b, b'&' | b'<' | b'>' | b'"' | b'\''));
                if !needs_escape {
                    Ok(Value::String(s))
                } else {
                    let text = std::str::from_utf8(&bytes).unwrap_or("");
                    Ok(Value::String(lua.create_string(escape_html(text))?))
                }
            }
            other => Ok(Value::String(
                lua.create_string(escape_html(&format!("{other:?}")))?,
            )),
        })?,
    )?;

    helpers.raw_set(
        "__attr",
        lua.create_function(|_, (name, val): (String, Value)| match val {
            Value::Nil | Value::Boolean(false) => Ok(String::new()),
            Value::Boolean(true) => Ok(format!(" {name}")),
            Value::Integer(n) => Ok(format!(" {name}=\"{n}\"")),
            Value::Number(f) => Ok(format!(" {name}=\"{f}\"")),
            Value::String(s) => Ok(format!(" {name}=\"{}\"", escape_html(&s.to_str()?))),
            other => Ok(format!(
                " {name}=\"{}\"",
                escape_html(&format!("{other:?}"))
            )),
        })?,
    )?;

    helpers.raw_set(
        "__render_comp",
        lua.create_function(|_, (comp, props): (Value, Table)| match comp {
            Value::Function(func) => {
                let res = func.call::<Value>(props)?;
                match res {
                    // A string returned by a component is **text**: it is
                    // escaped like any other interpolated value. A component
                    // that legitimately produces markup returns
                    // `html.raw(...)` (or a vnode), which is emitted as is.
                    Value::String(s) => Ok(escape_html(&s.to_str()?)),
                    other => render_vnode(&other),
                }
            }
            other => Err(mlua::Error::RuntimeError(format!(
                "template component is not callable: {other:?}"
            ))),
        })?,
    )?;

    let mt = lua.create_table_with_capacity(0, 1)?;
    mt.raw_set("__index", helpers)?;
    lua.set_named_registry_value(REG_KEY, mt.clone())?;
    Ok(mt)
}

pub fn render_compiled_template(
    lua: &Lua,
    compiled: &str,
    data: Option<Table>,
    chunk_name: &str,
    ctx: Option<&RuntimeContext>,
) -> LuaResult<String> {
    let mt = get_or_init_template_helpers(lua, ctx)?;
    let env = match data {
        Some(d) => d,
        None => lua.create_table()?,
    };
    env.set_metatable(Some(mt));

    let is_watch = crate::watch::watch_boot_id() > 0;
    if !is_watch {
        // Look up compiled Luau bytecode function in Lua app_data (zero re-parse/re-compile!)
        let cached_fn: Option<Function> = {
            if let Some(cache) = lua.app_data_ref::<TemplateBytecodeCache>() {
                if let Some(key) = cache.funcs.get(chunk_name) {
                    lua.registry_value::<Function>(key).ok()
                } else {
                    None
                }
            } else {
                None
            }
        };

        let func = if let Some(f) = cached_fn {
            f
        } else {
            let f = lua.load(compiled).set_name(chunk_name).into_function()?;
            let key = lua.create_registry_value(f.clone())?;
            if let Some(mut cache) = lua.app_data_mut::<TemplateBytecodeCache>() {
                cache.funcs.insert(chunk_name.to_string(), key);
            } else {
                let mut funcs = HashMap::new();
                funcs.insert(chunk_name.to_string(), key);
                lua.set_app_data(TemplateBytecodeCache { funcs });
            }
            f
        };

        func.set_environment(env)?;
        return func.call::<String>(());
    }

    lua.load(compiled)
        .set_name(chunk_name)
        .set_environment(env)
        .eval::<String>()
}
