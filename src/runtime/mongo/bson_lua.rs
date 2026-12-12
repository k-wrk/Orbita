use super::*;

// ============================================================================
// BSON <-> Lua conversion
// ============================================================================

/// Converts a Lua value into a BSON value.
pub(super) fn lua_to_bson(lua: &Lua, v: &Value) -> LuaResult<Bson> {
    Ok(match v {
        Value::Nil => Bson::Null,
        Value::Boolean(b) => Bson::Boolean(*b),
        Value::Integer(n) => Bson::Int64(*n as i64),
        Value::Number(f) => Bson::Double(*f),
        Value::String(s) => Bson::String(s.to_str()?.to_string()),
        Value::Table(t) => {
            // A table with a contiguous 1..n integer part is an array;
            // otherwise it is a document.
            let len = t.raw_len();
            let mut is_array = len > 0;
            if len > 0 {
                for i in 1..=len {
                    if t.raw_get::<Value>(i).is_err() {
                        is_array = false;
                        break;
                    }
                }
            }
            if is_array {
                let mut arr = Vec::with_capacity(len);
                for i in 1..=len {
                    let item: Value = t.raw_get(i)?;
                    arr.push(lua_to_bson(lua, &item)?);
                }
                Bson::Array(arr)
            } else {
                Bson::Document(lua_table_to_document(lua, t)?)
            }
        }
        Value::UserData(_) => Bson::String(format!("{v:?}")),
        _ => Bson::Null,
    })
}

/// Converts a Lua table into a BSON document.
pub(super) fn lua_table_to_document(lua: &Lua, t: &Table) -> LuaResult<Document> {
    let mut doc = Document::new();
    for pair in t.pairs::<String, Value>() {
        let (k, v) = pair?;
        let bson = lua_to_bson(lua, &v)?;
        doc.insert(k.clone(), coerce_field(&k, bson));
    }
    Ok(doc)
}

/// Converts a BSON value into a Lua value.
///
/// `ObjectId` becomes its hex string, `DateTime` becomes a readable string,
/// and `Int64` is clamped to Luau's 32-bit integer range (the same limitation
/// `ob:db` already has with PostgreSQL `bigint`).
pub(super) fn bson_to_lua_value(lua: &Lua, v: &Bson) -> LuaResult<Value> {
    Ok(match v {
        Bson::Double(f) => Value::Number(*f),
        Bson::String(s) => Value::String(lua.create_string(s)?),
        Bson::Array(a) => {
            let t = lua.create_table()?;
            for (i, item) in a.iter().enumerate() {
                t.set(i + 1, bson_to_lua_value(lua, item)?)?;
            }
            Value::Table(t)
        }
        Bson::Document(d) => Value::Table(bson_to_lua(lua, d)?),
        Bson::Boolean(b) => Value::Boolean(*b),
        Bson::Null => Value::Nil,
        Bson::Int32(i) => Value::Integer(*i),
        // Luau integers are 32-bit. Truncating an Int64 to `i32::MAX` would
        // silently corrupt the value (a large balance would read back as a
        // small positive number), so wider values are surfaced exactly:
        // as a float when the double can hold them precisely, and as a string
        // when even that is not enough.
        Bson::Int64(i) => match i32::try_from(*i) {
            Ok(small) => Value::Integer(small),
            // 2^53 is the largest integer a double holds exactly. The bound is
            // checked on the i64 itself: casting to f64 first would round the
            // value and hide the overflow.
            Err(_) if i.unsigned_abs() <= 9_007_199_254_740_992 => Value::Number(*i as f64),
            Err(_) => Value::String(lua.create_string(i.to_string())?),
        },
        Bson::ObjectId(oid) => Value::String(lua.create_string(oid.to_hex())?),
        Bson::DateTime(dt) => Value::String(lua.create_string(dt.to_string())?),
        Bson::Binary(b) => Value::String(lua.create_string(b.to_string())?),
        Bson::RegularExpression(r) => Value::String(lua.create_string(&r.pattern)?),
        other => Value::String(lua.create_string(format!("{other:?}"))?),
    })
}

/// Converts a BSON document into a Lua table.
pub(super) fn bson_to_lua(lua: &Lua, doc: &Document) -> LuaResult<Table> {
    let t = lua.create_table()?;
    for (k, v) in doc {
        t.set(k.as_str(), bson_to_lua_value(lua, v)?)?;
    }
    Ok(t)
}

/// Converts a list of BSON documents into a Lua array of tables.
pub(super) fn bson_docs_to_lua(lua: &Lua, docs: &[Document]) -> LuaResult<Table> {
    let out = lua.create_table()?;
    for (i, doc) in docs.iter().enumerate() {
        out.set(i + 1, bson_to_lua(lua, doc)?)?;
    }
    Ok(out)
}

/// Renders a BSON `_id` as the hex string Orbita exposes to Lua.
pub(super) fn bson_id_to_string(id: &Bson) -> String {
    match id {
        Bson::ObjectId(oid) => oid.to_hex(),
        Bson::String(s) => s.clone(),
        Bson::Int32(i) => i.to_string(),
        Bson::Int64(i) => i.to_string(),
        other => format!("{other:?}"),
    }
}

/// Extracts the documents from a BSON array reply.
pub(super) fn bson_array_docs(v: &Bson) -> Vec<Document> {
    match v {
        Bson::Array(a) => a
            .iter()
            .filter_map(|b| match b {
                Bson::Document(d) => Some(d.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Extracts the documents from a BSON array reply, keeping other values too.
pub(super) fn bson_array_values(v: &Bson) -> Vec<Bson> {
    match v {
        Bson::Array(a) => a.clone(),
        _ => Vec::new(),
    }
}

/// Reads a numeric BSON reply.
pub(super) fn bson_as_u64(v: &Bson) -> u64 {
    match v {
        Bson::Int32(i) => *i as u64,
        Bson::Int64(i) => *i as u64,
        Bson::Double(d) => *d as u64,
        Bson::Boolean(b) => u64::from(*b),
        _ => 0,
    }
}

/// Reads a document BSON reply.
pub(super) fn bson_as_document(v: &Bson) -> Option<Document> {
    match v {
        Bson::Document(d) => Some(d.clone()),
        _ => None,
    }
}

/// Reads a string BSON reply.
pub(super) fn bson_as_string(v: &Bson) -> String {
    match v {
        Bson::String(s) => s.clone(),
        Bson::ObjectId(oid) => oid.to_hex(),
        other => format!("{other:?}"),
    }
}

/// Coerces a field value: `_id` given as a 24-char hex string becomes an
/// `ObjectId`, so that `coll:find(id)` round-trips the value returned by
/// `coll:insert(row)`.
pub(super) fn coerce_field(key: &str, v: Bson) -> Bson {
    if key == "_id"
        && let Bson::String(s) = &v
        && let Ok(oid) = mongodb::bson::oid::ObjectId::parse_str(s)
    {
        return Bson::ObjectId(oid);
    }
    v
}
