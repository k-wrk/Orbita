use super::*;

// ============================================================================
// orb:sqlite (rusqlite bundled — prepared statement cache + WAL reader pool)
// ============================================================================

pub(super) struct SqliteDb {
    pub(super) conn: Arc<Mutex<Option<Connection>>>,
    pub(super) readers: Arc<Vec<Mutex<Connection>>>,
    pub(super) reader_idx: Arc<AtomicUsize>,
}

pub(super) fn query_uses_writer(sql: &str) -> bool {
    let trimmed = sql.trim_start();
    // Statements that depend on writer connection state or mutate DB
    let upper: String = trimmed
        .chars()
        .take(24)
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

pub(super) fn run_cached_query(
    lua: &Lua,
    conn: &Connection,
    sql: &str,
    sql_params: &[SqlValue],
) -> LuaResult<Table> {
    let mut stmt = conn
        .prepare_cached(sql)
        .map_err(|e| mlua::Error::RuntimeError(format!("sqlite.query prepare: {e}")))?;

    let col_count = stmt.column_count();
    let mut col_keys: Vec<mlua::String> = Vec::with_capacity(col_count);
    for i in 0..col_count {
        let name = stmt.column_name(i).unwrap_or("");
        col_keys.push(lua.create_string(name)?);
    }

    let mut rows = stmt
        .query(rusqlite::params_from_iter(sql_params.iter()))
        .map_err(|e| mlua::Error::RuntimeError(format!("sqlite.query: {e}")))?;

    let result = lua.create_table()?;
    let mut row_idx = 1usize;

    while let Some(row) = rows
        .next()
        .map_err(|e| mlua::Error::RuntimeError(format!("sqlite.query row: {e}")))?
    {
        let row_tbl = lua.create_table_with_capacity(0, col_count)?;
        for (i, col_key) in col_keys.iter().enumerate() {
            let val = row
                .get_ref(i)
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            let lua_val = match val {
                rusqlite::types::ValueRef::Null => Value::Nil,
                rusqlite::types::ValueRef::Integer(n) => {
                    if n >= i32::MIN as i64 && n <= i32::MAX as i64 {
                        Value::Integer(n as i32)
                    } else {
                        Value::Number(n as f64)
                    }
                }
                rusqlite::types::ValueRef::Real(f) => Value::Number(f),
                rusqlite::types::ValueRef::Text(bytes) => Value::String(lua.create_string(bytes)?),
                rusqlite::types::ValueRef::Blob(bytes) => Value::String(lua.create_string(bytes)?),
            };
            row_tbl.raw_set(col_key.clone(), lua_val)?;
        }
        result.raw_set(row_idx, row_tbl)?;
        row_idx += 1;
    }

    Ok(result)
}

impl UserData for SqliteDb {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("exec", |_, this, (sql, params): (String, Option<Table>)| {
            let guard = this
                .conn
                .lock()
                .map_err(|_| mlua::Error::RuntimeError("sqlite lock poisoned".to_string()))?;
            let conn = guard
                .as_ref()
                .ok_or_else(|| mlua::Error::RuntimeError("conexão sqlite fechada".to_string()))?;

            let sql_params = lua_table_to_sql_params(params)?;
            let mut stmt = conn
                .prepare_cached(&sql)
                .map_err(|e| mlua::Error::RuntimeError(format!("sqlite.exec: {e}")))?;
            let changed = stmt
                .execute(rusqlite::params_from_iter(sql_params.iter()))
                .map_err(|e| mlua::Error::RuntimeError(format!("sqlite.exec: {e}")))?;
            Ok(changed)
        });

        methods.add_method(
            "query",
            |lua, this, (sql, params): (String, Option<Table>)| {
                let sql_params = lua_table_to_sql_params(params)?;

                if !this.readers.is_empty() && !query_uses_writer(&sql) {
                    let idx = this.reader_idx.fetch_add(1, Ordering::Relaxed) % this.readers.len();
                    let guard = this.readers[idx].lock().map_err(|_| {
                        mlua::Error::RuntimeError("sqlite reader lock poisoned".to_string())
                    })?;
                    return run_cached_query(lua, &guard, &sql, &sql_params);
                }

                let guard = this
                    .conn
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("sqlite lock poisoned".to_string()))?;
                let conn = guard.as_ref().ok_or_else(|| {
                    mlua::Error::RuntimeError("conexão sqlite fechada".to_string())
                })?;

                run_cached_query(lua, conn, &sql, &sql_params)
            },
        );

        methods.add_method("close", |_, this, ()| {
            let mut guard = this
                .conn
                .lock()
                .map_err(|_| mlua::Error::RuntimeError("sqlite lock poisoned".to_string()))?;
            *guard = None;
            Ok(())
        });
    }
}

pub(super) fn lua_table_to_sql_params(params: Option<Table>) -> LuaResult<Vec<SqlValue>> {
    let mut out = Vec::new();
    let Some(tbl) = params else {
        return Ok(out);
    };
    let len = tbl.raw_len();
    for i in 1..=len {
        let v: Value = tbl.raw_get(i)?;
        let sv = match v {
            Value::Nil => SqlValue::Null,
            Value::Boolean(b) => SqlValue::Integer(if b { 1 } else { 0 }),
            Value::Integer(n) => SqlValue::Integer(n as i64),
            Value::Number(f) => SqlValue::Real(f),
            Value::String(s) => SqlValue::Text(s.to_str()?.to_string()),
            other => SqlValue::Text(format!("{other:?}")),
        };
        out.push(sv);
    }
    Ok(out)
}

pub(super) fn build_sqlite_module(lua: &Lua, ctx: RuntimeContext) -> LuaResult<Table> {
    let t = lua.create_table()?;
    let perms = ctx.permissions.clone();

    t.set(
        "open",
        lua.create_function(move |_, path: Option<String>| {
            let target = path.unwrap_or_else(|| ":memory:".to_string());
            let conn = if target == ":memory:" {
                Connection::open_in_memory()
            } else {
                let p = Path::new(&target);
                perms
                    .check_read(p)
                    .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                perms
                    .check_write(p)
                    .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                Connection::open(p)
            }
            .map_err(|e| mlua::Error::RuntimeError(format!("sqlite.open('{target}'): {e}")))?;

            let mut readers = Vec::new();
            if target != ":memory:" {
                let _ = conn.execute_batch(
                    "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA busy_timeout=5000; PRAGMA cache_size=-16000; PRAGMA temp_store=MEMORY;",
                );
                let p = Path::new(&target);
                for _ in 0..4 {
                    if let Ok(rconn) = Connection::open_with_flags(
                        p,
                        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
                            | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
                    ) {
                        let _ = rconn.execute_batch(
                            "PRAGMA busy_timeout=5000; PRAGMA cache_size=-16000; PRAGMA temp_store=MEMORY;",
                        );
                        readers.push(Mutex::new(rconn));
                    }
                }
            }

            Ok(SqliteDb {
                conn: Arc::new(Mutex::new(Some(conn))),
                readers: Arc::new(readers),
                reader_idx: Arc::new(AtomicUsize::new(0)),
            })
        })?,
    )?;

    Ok(t)
}
