use super::*;

/// Maps a SQL-style operator to its BSON equivalent.
pub(super) fn sql_operator_to_bson(op: &str) -> Option<&'static str> {
    match op {
        "=" => Some("$eq"),
        "!=" | "<>" => Some("$ne"),
        "<" => Some("$lt"),
        "<=" => Some("$lte"),
        ">" => Some("$gt"),
        ">=" => Some("$gte"),
        _ => None,
    }
}

/// Converts a SQL `LIKE` pattern into an anchored regular expression.
///
/// `%` matches any run of characters, `_` matches exactly one character, and
/// every other regular-expression metacharacter is escaped.
pub(super) fn like_to_regex(pattern: &str) -> String {
    let mut out = String::from("^");
    for ch in pattern.chars() {
        match ch {
            '%' => out.push_str(".*"),
            '_' => out.push('.'),
            '\\' | '.' | '+' | '*' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '^' | '$' | '|'
            | '/' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out.push('$');
    out
}

/// Builds a BSON regex value.
pub(super) fn regex_value(pattern: &str, options: &str) -> Bson {
    Bson::RegularExpression(Regex {
        pattern: pattern.to_string(),
        options: options.to_string(),
    })
}

/// Returns true when every key of `t` is a recognised operator.
pub(super) fn is_operator_table(t: &Table) -> LuaResult<bool> {
    let mut any = false;
    for pair in t.pairs::<String, Value>() {
        let (k, _) = pair?;
        any = true;
        if !(BSON_OPERATORS.contains(&k.as_str()) || sql_operator_to_bson(&k).is_some()) {
            return Ok(false);
        }
    }
    Ok(any)
}

/// Converts a Lua table into a BSON filter document.
///
/// Supported shapes:
///   `{ name = "Ada" }`                  -> `{ name: "Ada" }`
///   `{ age = { [">"] = 30 } }`          -> `{ age: { $gt: 30 } }`
///   `{ age = { ["$gte"] = 30 } }`       -> `{ age: { $gte: 30 } }`
///   `{ ["$or"] = { { a = 1 }, { b = 2 } } }` -> `{ $or: [ {a:1}, {b:2} ] }`
///   `{ deleted = nil }`                 -> `{ deleted: null }`
pub(super) fn lua_filter_to_bson(lua: &Lua, t: &Table) -> LuaResult<Document> {
    let mut doc = Document::new();

    for pair in t.pairs::<String, Value>() {
        let (k, v) = pair?;

        if LOGICAL_OPERATORS.contains(&k.as_str()) {
            let Value::Table(items) = v else {
                return Err(mlua::Error::RuntimeError(format!(
                    "ob:mongo logical operator '{k}' expects an array of filters"
                )));
            };
            let len = items.raw_len();
            let mut arr = Vec::with_capacity(len);
            for i in 1..=len {
                let sub: Table = items.raw_get(i)?;
                arr.push(Bson::Document(lua_filter_to_bson(lua, &sub)?));
            }
            doc.insert(k, Bson::Array(arr));
            continue;
        }

        match v {
            Value::Nil => {
                doc.insert(k, Bson::Null);
            }
            Value::Table(sub) => {
                if is_operator_table(&sub)? {
                    let mut ops = Document::new();
                    for pair in sub.pairs::<String, Value>() {
                        let (op, val) = pair?;
                        let bson_op = if BSON_OPERATORS.contains(&op.as_str()) {
                            op.clone()
                        } else if let Some(mapped) = sql_operator_to_bson(&op) {
                            mapped.to_string()
                        } else {
                            return Err(mlua::Error::RuntimeError(format!(
                                "ob:mongo unsupported operator '{op}'"
                            )));
                        };
                        let value = lua_to_bson(lua, &val)?;
                        ops.insert(bson_op, value);
                    }
                    doc.insert(k, Bson::Document(ops));
                } else {
                    // A nested document matched exactly.
                    doc.insert(k, Bson::Document(lua_filter_to_bson(lua, &sub)?));
                }
            }
            _ => {
                let bson = lua_to_bson(lua, &v)?;
                doc.insert(k.clone(), coerce_field(&k, bson));
            }
        }
    }

    Ok(doc)
}

/// Builds the `$and` document combining several accumulated filters.
pub(super) fn combine_filters(filters: &[Document]) -> Document {
    match filters.len() {
        0 => Document::new(),
        1 => filters[0].clone(),
        _ => {
            let mut d = Document::new();
            d.insert(
                "$and",
                Bson::Array(filters.iter().cloned().map(Bson::Document).collect()),
            );
            d
        }
    }
}

/// Builds a filter matching a document by its `_id`.
pub(super) fn id_filter(id: &Value) -> LuaResult<Document> {
    let mut d = Document::new();
    let bson = match id {
        Value::String(s) => Bson::String(s.to_str()?.to_string()),
        Value::Integer(n) => Bson::Int64(*n as i64),
        Value::Number(f) => Bson::Double(*f),
        other => {
            return Err(mlua::Error::RuntimeError(format!(
                "ob:mongo id must be a string or number, got {other:?}"
            )));
        }
    };
    d.insert("_id", coerce_field("_id", bson));
    Ok(d)
}
