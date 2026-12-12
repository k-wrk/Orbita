//! Query execution shared by `ob:db` (SQLite backend) and `ob:sqlite`.
//!
//! Both modules used to carry their own copy; the only differences were the error prefix and a
//! prefix-length constant that did not change the result.

use mlua::{Lua, Result as LuaResult, Table, Value};
use rusqlite::{Connection, types::Value as SqlValue};

/// Whether a statement must run on the writer connection (it mutates the database or depends on
/// connection state) instead of one of the read-only pool connections.
pub(crate) fn uses_writer(sql: &str) -> bool {
    let trimmed = sql.trim_start();
    let upper: String = trimmed
        .chars()
        .take(16)
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if upper.starts_with("PRAGMA")
        || upper.starts_with("INSERT")
        || upper.starts_with("UPDATE")
        || upper.starts_with("DELETE")
        || upper.starts_with("CREATE")
        || upper.starts_with("DROP")
        || upper.starts_with("ALTER")
        || upper.starts_with("BEGIN")
        || upper.starts_with("COMMIT")
        || upper.starts_with("ROLLBACK")
    {
        return true;
    }
    let lower = sql.to_ascii_lowercase();
    lower.contains("last_insert_rowid") || lower.contains("changes()")
}

/// Runs a prepared (cached) statement and returns the rows as a Lua array of tables.
/// `label` prefixes error messages (`"ob:db"`, `"ob:sqlite"`).
pub(crate) fn run_cached_query(
    lua: &Lua,
    conn: &Connection,
    sql: &str,
    params: &[SqlValue],
    label: &str,
) -> LuaResult<Table> {
    let mut stmt = conn
        .prepare_cached(sql)
        .map_err(|e| mlua::Error::RuntimeError(format!("{label} prepare: {e} (SQL: {sql})")))?;
    let col_count = stmt.column_count();
    let mut col_keys: Vec<mlua::String> = Vec::with_capacity(col_count);
    for i in 0..col_count {
        let name = stmt.column_name(i).unwrap_or("");
        col_keys.push(lua.create_string(name)?);
    }

    let mut rows = stmt
        .query(rusqlite::params_from_iter(params.iter()))
        .map_err(|e| mlua::Error::RuntimeError(format!("{label} query: {e}")))?;

    let result = lua.create_table()?;
    let mut idx = 1usize;
    while let Some(row) = rows
        .next()
        .map_err(|e| mlua::Error::RuntimeError(format!("{label} row: {e}")))?
    {
        let row_tbl = lua.create_table_with_capacity(0, col_count)?;
        for (i, col_key) in col_keys.iter().enumerate() {
            let val = row
                .get_ref(i)
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            let lua_val = match val {
                rusqlite::types::ValueRef::Null => Value::Nil,
                rusqlite::types::ValueRef::Integer(n) => match i32::try_from(n) {
                    Ok(small) => Value::Integer(small),
                    Err(_) => Value::Number(n as f64),
                },
                rusqlite::types::ValueRef::Real(f) => Value::Number(f),
                rusqlite::types::ValueRef::Text(b) => Value::String(lua.create_string(b)?),
                rusqlite::types::ValueRef::Blob(b) => Value::String(lua.create_string(b)?),
            };
            row_tbl.raw_set(col_key.clone(), lua_val)?;
        }
        result.raw_set(idx, row_tbl)?;
        idx += 1;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writer_detection() {
        for sql in [
            "INSERT INTO t VALUES (1)",
            "  update t set a=1",
            "PRAGMA x",
            "begin",
            "SELECT last_insert_rowid()",
        ] {
            assert!(uses_writer(sql), "{sql}");
        }
        for sql in [
            "SELECT * FROM t",
            "  select 1",
            "WITH x AS (SELECT 1) SELECT * FROM x",
        ] {
            assert!(!uses_writer(sql), "{sql}");
        }
    }

    #[test]
    fn rows_come_back_as_lua_tables_with_error_labels() {
        let lua = Lua::new();
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE t (a INTEGER, b TEXT); INSERT INTO t VALUES (1,'x'),(9999999999,NULL);",
        )
        .unwrap();
        let t =
            run_cached_query(&lua, &conn, "SELECT a, b FROM t ORDER BY a", &[], "ob:db").unwrap();
        let first: Table = t.get(1).unwrap();
        assert_eq!(first.get::<i64>("a").unwrap(), 1);
        assert_eq!(first.get::<String>("b").unwrap(), "x");
        let second: Table = t.get(2).unwrap();
        assert_eq!(second.get::<f64>("a").unwrap(), 9_999_999_999.0);
        assert!(second.get::<Value>("b").unwrap().is_nil());

        let err = run_cached_query(&lua, &conn, "SELEC nope", &[], "ob:sqlite").unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("ob:sqlite prepare") && msg.contains("SELEC nope"),
            "{msg}"
        );
    }
}
