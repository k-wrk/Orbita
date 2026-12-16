//! `ctx:upload(field, opts)`: the uploaded file, checked against a size and the types its own bytes
//! show, or a problem+json answer to return as is.

use super::*;
use crate::runtime::upload;

fn size_option(opts: &Table) -> LuaResult<Option<u64>> {
    Ok(match opts.get::<Value>("max_size")? {
        Value::Nil => None,
        Value::Integer(n) => Some(n.max(0) as u64),
        Value::Number(n) => Some(n.max(0.0) as u64),
        Value::String(s) => {
            let text = s.to_str()?;
            Some(upload::parse_size(&text).ok_or_else(|| {
                mlua::Error::RuntimeError(format!("ctx:upload: bad max_size '{text}'"))
            })?)
        }
        _ => {
            return Err(mlua::Error::RuntimeError(
                "ctx:upload: max_size is a number of bytes or text like \"2mb\"".into(),
            ));
        }
    })
}

pub(super) fn add_upload_method(lua: &Lua, methods: &Table) -> LuaResult<()> {
    methods.raw_set(
        "upload",
        lua.create_function(|lua, (this, field, opts): (Table, String, Option<Table>)| {
            let opts = match opts {
                Some(o) => o,
                None => lua.create_table()?,
            };
            let max = size_option(&opts)?;
            let types: Vec<String> = match opts.get::<Value>("types")? {
                Value::Table(t) => t.sequence_values::<String>().collect::<Result<_, _>>()?,
                Value::String(s) => vec![s.to_str()?.to_string()],
                _ => Vec::new(),
            };
            let required = opts.get::<Option<bool>>("required")?.unwrap_or(true);

            let files: Table = this.get::<Function>("files")?.call(this.clone())?;
            let problem = this.get::<Function>("problem")?;
            let refuse = |status: u16, code: &str, detail: String| -> LuaResult<MultiValue> {
                let extra = lua.create_table()?;
                extra.set("code", code)?;
                extra.set("field", field.as_str())?;
                let resp: Value = problem.call((this.clone(), status, detail, extra))?;
                Ok(MultiValue::from_vec(vec![Value::Nil, resp]))
            };

            let Ok(file) = files.get::<Table>(field.as_str()) else {
                return if required {
                    refuse(
                        422,
                        "upload_missing",
                        format!("The file \"{field}\" is required."),
                    )
                } else {
                    Ok(MultiValue::from_vec(vec![Value::Nil, Value::Nil]))
                };
            };
            let data = file.get::<mlua::String>("data")?;
            match upload::check(&data.as_bytes(), max, &types) {
                Ok(seen) => {
                    file.set("type", seen)?;
                    Ok(MultiValue::from_vec(vec![Value::Table(file), Value::Nil]))
                }
                Err(r) => refuse(r.status, r.code, r.detail),
            }
        })?,
    )
}
