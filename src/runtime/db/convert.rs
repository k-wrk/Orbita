use super::*;

pub(super) fn lua_val_to_sql(v: Value) -> LuaResult<SqlValue> {
    Ok(match v {
        Value::Nil => SqlValue::Null,
        Value::Boolean(b) => SqlValue::Integer(if b { 1 } else { 0 }),
        Value::Integer(n) => SqlValue::Integer(n as i64),
        Value::Number(f) => SqlValue::Real(f),
        Value::String(s) => SqlValue::Text(s.to_str()?.to_string()),
        other => SqlValue::Text(format!("{other:?}")),
    })
}

pub(crate) fn lua_table_to_sql_params(params: Option<Table>) -> LuaResult<Vec<SqlValue>> {
    let mut out = Vec::new();
    let Some(tbl) = params else {
        return Ok(out);
    };
    let len = tbl.raw_len();
    for i in 1..=len {
        let v: Value = tbl.raw_get(i)?;
        out.push(lua_val_to_sql(v)?);
    }
    Ok(out)
}

pub(super) fn build_where_from_table(tbl: &Table) -> LuaResult<(String, Vec<SqlValue>)> {
    let mut clauses = Vec::new();
    let mut params = Vec::new();
    for pair in tbl.pairs::<String, Value>() {
        let (k, v) = pair?;
        validate_col_ref(&k)?;
        if matches!(v, Value::Nil) {
            clauses.push(format!("{k} IS NULL"));
        } else {
            clauses.push(format!("{k} = ?"));
            params.push(lua_val_to_sql(v)?);
        }
    }
    Ok((clauses.join(" AND "), params))
}
