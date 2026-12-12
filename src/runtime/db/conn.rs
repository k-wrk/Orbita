use super::*;

// ============================================================================
// Database connection (OrbDb — SQLite, PostgreSQL, MySQL)
// ============================================================================

pub(super) enum DbBackend {
    Sqlite {
        conn: Arc<Mutex<Option<Connection>>>,
        readers: Arc<Vec<Mutex<Connection>>>,
        reader_idx: Arc<AtomicUsize>,
    },
    Postgres {
        driver: Arc<PgDriver>,
    },
    Mysql {
        pool: Arc<Mutex<Option<mysql::Pool>>>,
        tx_conn: Arc<Mutex<Option<mysql::PooledConn>>>,
    },
}

#[derive(Clone)]
pub(super) struct OrbDb {
    pub(super) backend: Arc<DbBackend>,
    pub(super) dialect: DbDialect,
    pub(super) in_tx: Arc<AtomicBool>,
}

pub(super) fn db_open_with_pool(target: &str, conn: Connection) -> OrbDb {
    let mut readers = Vec::new();
    if target != ":memory:" {
        let _ = conn.execute_batch(
            "PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA busy_timeout = 5000; PRAGMA cache_size = -16000; PRAGMA temp_store = MEMORY;",
        );
        let p = Path::new(target);
        for _ in 0..4 {
            if let Ok(rconn) = Connection::open_with_flags(
                p,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
                    | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
            ) {
                let _ = rconn.execute_batch(
                    "PRAGMA busy_timeout = 5000; PRAGMA cache_size = -16000; PRAGMA temp_store = MEMORY;",
                );
                readers.push(Mutex::new(rconn));
            }
        }
    } else {
        let _ = conn.execute_batch("PRAGMA foreign_keys = ON;");
    }

    OrbDb {
        backend: Arc::new(DbBackend::Sqlite {
            conn: Arc::new(Mutex::new(Some(conn))),
            readers: Arc::new(readers),
            reader_idx: Arc::new(AtomicUsize::new(0)),
        }),
        dialect: DbDialect::Sqlite,
        in_tx: Arc::new(AtomicBool::new(false)),
    }
}

pub(super) fn open_orb_db(
    target: &str,
    perms: &crate::permissions::Permissions,
) -> LuaResult<OrbDb> {
    // MongoDB is a document store, not a SQL engine: it has no `exec`/`query`,
    // no `CREATE TABLE` and no `.sql` migrations. It lives in its own module
    // (`ob:mongo`) instead of being forced into this SQL layer.
    let lower = target.trim().to_ascii_lowercase();
    if lower.starts_with("mongodb://") || lower.starts_with("mongodb+srv://") {
        return Err(mlua::Error::RuntimeError(format!(
            "ob:db does not support MongoDB. Use require(\"ob:mongo\").connect(\"{target}\") instead."
        )));
    }

    match DbDialect::from_target(target) {
        DbDialect::Postgres => {
            perms
                .check_net(target)
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            let driver = PgDriver::spawn(target, PG_POOL_SIZE)
                .map_err(|e| mlua::Error::RuntimeError(format!("ob:db postgres connect: {e}")))?;
            Ok(OrbDb {
                backend: Arc::new(DbBackend::Postgres {
                    driver: Arc::new(driver),
                }),
                dialect: DbDialect::Postgres,
                in_tx: Arc::new(AtomicBool::new(false)),
            })
        }
        DbDialect::Mysql => {
            perms
                .check_net(target)
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            let pool = mysql::Pool::new(target)
                .map_err(|e| mlua::Error::RuntimeError(format!("ob:db mysql connect: {e}")))?;
            Ok(OrbDb {
                backend: Arc::new(DbBackend::Mysql {
                    pool: Arc::new(Mutex::new(Some(pool))),
                    tx_conn: Arc::new(Mutex::new(None)),
                }),
                dialect: DbDialect::Mysql,
                in_tx: Arc::new(AtomicBool::new(false)),
            })
        }
        DbDialect::Sqlite => {
            let conn = if target == ":memory:" {
                Connection::open_in_memory()
            } else {
                let p = Path::new(target);
                perms
                    .check_read(p)
                    .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                perms
                    .check_write(p)
                    .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                if let Some(parent) = p.parent()
                    && !parent.as_os_str().is_empty()
                {
                    let _ = std::fs::create_dir_all(parent);
                }
                Connection::open(p)
            }
            .map_err(|e| mlua::Error::RuntimeError(format!("ob:db sqlite('{target}'): {e}")))?;
            Ok(db_open_with_pool(target, conn))
        }
    }
}

pub(super) fn db_query_uses_writer(sql: &str) -> bool {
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

pub(super) fn run_db_cached_query(
    lua: &Lua,
    conn: &Connection,
    sql: &str,
    params: &[SqlValue],
) -> LuaResult<Table> {
    let mut stmt = conn
        .prepare_cached(sql)
        .map_err(|e| mlua::Error::RuntimeError(format!("ob:db prepare: {e} (SQL: {sql})")))?;
    let col_count = stmt.column_count();
    let mut col_keys: Vec<mlua::String> = Vec::with_capacity(col_count);
    for i in 0..col_count {
        let name = stmt.column_name(i).unwrap_or("");
        col_keys.push(lua.create_string(name)?);
    }

    let mut rows = stmt
        .query(rusqlite::params_from_iter(params.iter()))
        .map_err(|e| mlua::Error::RuntimeError(format!("ob:db query: {e}")))?;

    let result = lua.create_table()?;
    let mut idx = 1usize;
    while let Some(row) = rows
        .next()
        .map_err(|e| mlua::Error::RuntimeError(format!("ob:db row: {e}")))?
    {
        let row_tbl = lua.create_table_with_capacity(0, col_count)?;
        for (i, col_key) in col_keys.iter().enumerate() {
            let val = row
                .get_ref(i)
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            let lua_val = match val {
                rusqlite::types::ValueRef::Null => Value::Nil,
                rusqlite::types::ValueRef::Integer(n) => {
                    if let Ok(i32_val) = i32::try_from(n) {
                        Value::Integer(i32_val)
                    } else {
                        Value::Number(n as f64)
                    }
                }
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

pub(super) fn sql_value_to_mysql(v: &SqlValue) -> mysql::Value {
    match v {
        SqlValue::Null => mysql::Value::NULL,
        SqlValue::Integer(n) => mysql::Value::Int(*n),
        SqlValue::Real(f) => mysql::Value::Double(*f),
        SqlValue::Text(s) => mysql::Value::Bytes(s.as_bytes().to_vec()),
        SqlValue::Blob(b) => mysql::Value::Bytes(b.clone()),
    }
}

pub(super) fn mysql_val_to_lua(lua: &Lua, val: mysql::Value) -> LuaResult<Value> {
    Ok(match val {
        mysql::Value::NULL => Value::Nil,
        mysql::Value::Int(n) => {
            if let Ok(i32_v) = i32::try_from(n) {
                Value::Integer(i32_v)
            } else {
                Value::Number(n as f64)
            }
        }
        mysql::Value::UInt(n) => {
            if let Ok(i32_v) = i32::try_from(n) {
                Value::Integer(i32_v)
            } else {
                Value::Number(n as f64)
            }
        }
        mysql::Value::Float(f) => Value::Number(f as f64),
        mysql::Value::Double(f) => Value::Number(f),
        mysql::Value::Bytes(b) => Value::String(lua.create_string(&b)?),
        other => Value::String(lua.create_string(format!("{other:?}"))?),
    })
}

impl OrbDb {
    pub(super) fn exec_sql(&self, sql: &str, params: &[SqlValue]) -> LuaResult<usize> {
        match self.backend.as_ref() {
            DbBackend::Sqlite { conn, .. } => {
                let guard = conn
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("ob:db lock poisoned".into()))?;
                let c = guard.as_ref().ok_or_else(|| {
                    mlua::Error::RuntimeError("ob:db connection is closed".into())
                })?;
                let mut stmt = c.prepare_cached(sql).map_err(|e| {
                    mlua::Error::RuntimeError(format!("ob:db exec: {e} (SQL: {sql})"))
                })?;
                stmt.execute(rusqlite::params_from_iter(params.iter()))
                    .map_err(|e| mlua::Error::RuntimeError(format!("ob:db exec: {e} (SQL: {sql})")))
            }
            DbBackend::Postgres { driver } => {
                let pg_sql = rewrite_pg_placeholders(sql);
                let in_tx = self.in_tx.load(Ordering::Relaxed);
                let slot = driver.slot(in_tx);
                let (reply_tx, reply_rx) = std::sync::mpsc::channel();
                driver
                    .send(
                        slot,
                        PgCmd::Execute {
                            sql: pg_sql.clone(),
                            params: params.to_vec(),
                            reply: reply_tx,
                        },
                    )
                    .map_err(mlua::Error::RuntimeError)?;
                let n = driver
                    .wait(reply_rx)
                    .map_err(mlua::Error::RuntimeError)
                    .map_err(|e| {
                        mlua::Error::RuntimeError(format!(
                            "ob:db postgres exec: {e} (SQL: {pg_sql})"
                        ))
                    })?;
                Ok(n as usize)
            }
            DbBackend::Mysql { pool, tx_conn } => {
                let my_params: Vec<mysql::Value> = params.iter().map(sql_value_to_mysql).collect();
                if self.in_tx.load(Ordering::Relaxed) {
                    let mut tx_guard = tx_conn.lock().map_err(|_| {
                        mlua::Error::RuntimeError("ob:db mysql tx lock poisoned".into())
                    })?;
                    if let Some(ref mut c) = *tx_guard {
                        c.exec_drop(sql, mysql::Params::Positional(my_params))
                            .map_err(|e| {
                                mlua::Error::RuntimeError(format!(
                                    "ob:db mysql exec: {e} (SQL: {sql})"
                                ))
                            })?;
                        return Ok(c.affected_rows() as usize);
                    }
                }
                let pool_guard = pool
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("ob:db mysql lock poisoned".into()))?;
                let p = pool_guard.as_ref().ok_or_else(|| {
                    mlua::Error::RuntimeError("ob:db connection is closed".into())
                })?;
                let mut c = p
                    .get_conn()
                    .map_err(|e| mlua::Error::RuntimeError(format!("ob:db mysql get_conn: {e}")))?;
                c.exec_drop(sql, mysql::Params::Positional(my_params))
                    .map_err(|e| {
                        mlua::Error::RuntimeError(format!("ob:db mysql exec: {e} (SQL: {sql})"))
                    })?;
                Ok(c.affected_rows() as usize)
            }
        }
    }

    pub(super) fn exec_insert_id(
        &self,
        sql: &str,
        params: &[SqlValue],
        pk_col: &str,
    ) -> LuaResult<i64> {
        match self.backend.as_ref() {
            DbBackend::Sqlite { conn, .. } => {
                let guard = conn
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("ob:db lock poisoned".into()))?;
                let c = guard.as_ref().ok_or_else(|| {
                    mlua::Error::RuntimeError("ob:db connection is closed".into())
                })?;
                let mut stmt = c.prepare_cached(sql).map_err(|e| {
                    mlua::Error::RuntimeError(format!("ob:db insert: {e} (SQL: {sql})"))
                })?;
                stmt.execute(rusqlite::params_from_iter(params.iter()))
                    .map_err(|e| {
                        mlua::Error::RuntimeError(format!("ob:db insert: {e} (SQL: {sql})"))
                    })?;
                Ok(c.last_insert_rowid())
            }
            DbBackend::Postgres { driver } => {
                let pg_sql = format!("{} RETURNING {pk_col}", rewrite_pg_placeholders(sql));
                let in_tx = self.in_tx.load(Ordering::Relaxed);
                let slot = driver.slot(in_tx);
                let (reply_tx, reply_rx) = std::sync::mpsc::channel();
                driver
                    .send(
                        slot,
                        PgCmd::QueryOne {
                            sql: pg_sql.clone(),
                            params: params.to_vec(),
                            reply: reply_tx,
                        },
                    )
                    .map_err(mlua::Error::RuntimeError)?;
                let row = driver
                    .wait(reply_rx)
                    .map_err(mlua::Error::RuntimeError)
                    .map_err(|e| {
                        mlua::Error::RuntimeError(format!(
                            "ob:db postgres insert: {e} (SQL: {pg_sql})"
                        ))
                    })?;
                let Some(row) = row else {
                    return Ok(0);
                };
                if let Ok(id) = row.try_get::<_, i64>(0) {
                    Ok(id)
                } else if let Ok(id) = row.try_get::<_, i32>(0) {
                    Ok(id as i64)
                } else {
                    Ok(0)
                }
            }
            DbBackend::Mysql { pool, tx_conn } => {
                let my_params: Vec<mysql::Value> = params.iter().map(sql_value_to_mysql).collect();
                if self.in_tx.load(Ordering::Relaxed) {
                    let mut tx_guard = tx_conn.lock().map_err(|_| {
                        mlua::Error::RuntimeError("ob:db mysql tx lock poisoned".into())
                    })?;
                    if let Some(ref mut c) = *tx_guard {
                        c.exec_drop(sql, mysql::Params::Positional(my_params))
                            .map_err(|e| {
                                mlua::Error::RuntimeError(format!("ob:db mysql insert: {e}"))
                            })?;
                        return Ok(c.last_insert_id() as i64);
                    }
                }
                let pool_guard = pool
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("ob:db mysql lock poisoned".into()))?;
                let p = pool_guard.as_ref().ok_or_else(|| {
                    mlua::Error::RuntimeError("ob:db connection is closed".into())
                })?;
                let mut c = p
                    .get_conn()
                    .map_err(|e| mlua::Error::RuntimeError(format!("ob:db mysql get_conn: {e}")))?;
                c.exec_drop(sql, mysql::Params::Positional(my_params))
                    .map_err(|e| mlua::Error::RuntimeError(format!("ob:db mysql insert: {e}")))?;
                Ok(c.last_insert_id() as i64)
            }
        }
    }

    pub(super) fn query_rows(&self, lua: &Lua, sql: &str, params: &[SqlValue]) -> LuaResult<Table> {
        match self.backend.as_ref() {
            DbBackend::Sqlite {
                conn,
                readers,
                reader_idx,
            } => {
                if !readers.is_empty()
                    && !self.in_tx.load(Ordering::Relaxed)
                    && !db_query_uses_writer(sql)
                {
                    let idx = reader_idx.fetch_add(1, Ordering::Relaxed) % readers.len();
                    let guard = readers[idx].lock().map_err(|_| {
                        mlua::Error::RuntimeError("ob:db reader lock poisoned".into())
                    })?;
                    return run_db_cached_query(lua, &guard, sql, params);
                }
                let guard = conn
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("ob:db lock poisoned".into()))?;
                let c = guard.as_ref().ok_or_else(|| {
                    mlua::Error::RuntimeError("ob:db connection is closed".into())
                })?;
                run_db_cached_query(lua, c, sql, params)
            }
            DbBackend::Postgres { driver } => {
                let pg_sql = rewrite_pg_placeholders(sql);
                let in_tx = self.in_tx.load(Ordering::Relaxed);
                let slot = driver.slot(in_tx);
                let (reply_tx, reply_rx) = std::sync::mpsc::channel();
                driver
                    .send(
                        slot,
                        PgCmd::Query {
                            sql: pg_sql.clone(),
                            params: params.to_vec(),
                            reply: reply_tx,
                        },
                    )
                    .map_err(mlua::Error::RuntimeError)?;
                let rows = driver
                    .wait(reply_rx)
                    .map_err(mlua::Error::RuntimeError)
                    .map_err(|e| {
                        mlua::Error::RuntimeError(format!(
                            "ob:db postgres query: {e} (SQL: {pg_sql})"
                        ))
                    })?;
                let result = lua.create_table()?;
                for (row_idx, row) in rows.iter().enumerate() {
                    let cols = row.columns();
                    let row_tbl = lua.create_table_with_capacity(0, cols.len())?;
                    for (ci, col) in cols.iter().enumerate() {
                        let v = pg_row_value_to_lua(lua, row, ci)?;
                        row_tbl.raw_set(col.name(), v)?;
                    }
                    result.raw_set(row_idx + 1, row_tbl)?;
                }
                Ok(result)
            }
            DbBackend::Mysql { pool, tx_conn } => {
                let my_params: Vec<mysql::Value> = params.iter().map(sql_value_to_mysql).collect();
                let mut rows_out: Vec<mysql::Row> = if self.in_tx.load(Ordering::Relaxed) {
                    let mut tx_guard = tx_conn.lock().map_err(|_| {
                        mlua::Error::RuntimeError("ob:db mysql tx lock poisoned".into())
                    })?;
                    if let Some(ref mut c) = *tx_guard {
                        c.exec(sql, mysql::Params::Positional(my_params))
                            .map_err(|e| {
                                mlua::Error::RuntimeError(format!(
                                    "ob:db mysql query: {e} (SQL: {sql})"
                                ))
                            })?
                    } else {
                        Vec::new()
                    }
                } else {
                    let pool_guard = pool.lock().map_err(|_| {
                        mlua::Error::RuntimeError("ob:db mysql lock poisoned".into())
                    })?;
                    let p = pool_guard.as_ref().ok_or_else(|| {
                        mlua::Error::RuntimeError("ob:db connection is closed".into())
                    })?;
                    let mut c = p.get_conn().map_err(|e| {
                        mlua::Error::RuntimeError(format!("ob:db mysql get_conn: {e}"))
                    })?;
                    c.exec(sql, mysql::Params::Positional(my_params))
                        .map_err(|e| {
                            mlua::Error::RuntimeError(format!(
                                "ob:db mysql query: {e} (SQL: {sql})"
                            ))
                        })?
                };

                let result = lua.create_table()?;
                for (row_idx, row) in rows_out.drain(..).enumerate() {
                    let cols = row.columns_ref().to_vec();
                    let row_tbl = lua.create_table_with_capacity(0, cols.len())?;
                    let vals = row.unwrap();
                    for (col, val) in cols.iter().zip(vals) {
                        let name = col.name_str();
                        row_tbl.raw_set(name.as_ref(), mysql_val_to_lua(lua, val)?)?;
                    }
                    result.raw_set(row_idx + 1, row_tbl)?;
                }
                Ok(result)
            }
        }
    }

    pub(super) fn begin_tx(&self) -> LuaResult<()> {
        if let DbBackend::Mysql { pool, tx_conn } = self.backend.as_ref() {
            let pool_guard = pool
                .lock()
                .map_err(|_| mlua::Error::RuntimeError("ob:db mysql lock poisoned".into()))?;
            let p = pool_guard
                .as_ref()
                .ok_or_else(|| mlua::Error::RuntimeError("ob:db connection is closed".into()))?;
            let mut c = p
                .get_conn()
                .map_err(|e| mlua::Error::RuntimeError(format!("ob:db mysql tx: {e}")))?;
            c.query_drop("START TRANSACTION")
                .map_err(|e| mlua::Error::RuntimeError(format!("ob:db mysql tx: {e}")))?;
            *tx_conn.lock().unwrap() = Some(c);
            return Ok(());
        }
        self.exec_sql("BEGIN", &[])?;
        Ok(())
    }

    pub(super) fn commit_tx(&self) -> LuaResult<()> {
        if let DbBackend::Mysql { tx_conn, .. } = self.backend.as_ref() {
            if let Some(mut c) = tx_conn.lock().unwrap().take() {
                c.query_drop("COMMIT")
                    .map_err(|e| mlua::Error::RuntimeError(format!("ob:db mysql commit: {e}")))?;
            }
            return Ok(());
        }
        self.exec_sql("COMMIT", &[])?;
        Ok(())
    }

    pub(super) fn rollback_tx(&self) -> LuaResult<()> {
        if let DbBackend::Mysql { tx_conn, .. } = self.backend.as_ref() {
            if let Some(mut c) = tx_conn.lock().unwrap().take() {
                let _ = c.query_drop("ROLLBACK");
            }
            return Ok(());
        }
        let _ = self.exec_sql("ROLLBACK", &[]);
        Ok(())
    }

    pub(super) fn close(&self) -> LuaResult<()> {
        match self.backend.as_ref() {
            DbBackend::Sqlite { conn, .. } => {
                *conn.lock().unwrap() = None;
            }
            DbBackend::Postgres { .. } => {
                // The driver thread is stopped when the backend is dropped.
            }
            DbBackend::Mysql { pool, tx_conn } => {
                *tx_conn.lock().unwrap() = None;
                *pool.lock().unwrap() = None;
            }
        }
        Ok(())
    }
}

impl UserData for OrbDb {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        // db:table("tasks", { id = db_mod.integer():primary_key(), ... })
        methods.add_method("table", |lua, this, (name, cols_tbl): (String, Table)| {
            validate_ident(&name)?;
            let mut cols: Vec<(String, ColumnSpec)> = Vec::new();
            let mut pk_col = "id".to_string();

            for pair in cols_tbl.pairs::<String, AnyUserData>() {
                let (col_name, ud) = pair?;
                validate_ident(&col_name)?;
                let spec = ud.borrow::<ColumnBuilder>()?.snapshot();
                if spec.primary_key {
                    pk_col = col_name.clone();
                }
                cols.push((col_name, spec));
            }
            // Ordena PK primeiro, depois alfabeticamente para DDL determinístico
            cols.sort_by(|a, b| {
                b.1.primary_key
                    .cmp(&a.1.primary_key)
                    .then_with(|| a.0.cmp(&b.0))
            });

            lua.create_userdata(OrbTable {
                db: this.clone(),
                name,
                pk_col,
                columns: Arc::new(cols),
            })
        });

        // db:create_tables(Users, Tasks, ...) — estilo Exposed SchemaUtils.create(...)
        methods.add_method("create_tables", |_, this, args: MultiValue| {
            for val in args {
                if let Value::UserData(ud) = val {
                    let tbl = ud.borrow::<OrbTable>()?;
                    let ddl = tbl.build_create_sql();
                    this.exec_sql(&ddl, &[])?;
                }
            }
            Ok(())
        });

        // db:driver() -> "sqlite" | "postgres" | "mysql"
        methods.add_method("driver", |_, this, ()| Ok(this.dialect.as_str()));

        // db:transaction(function() ... end)
        methods.add_method("transaction", |_, this, func: Function| {
            this.in_tx.store(true, Ordering::Relaxed);
            let res = (|| {
                this.begin_tx()?;
                match func.call::<Value>(()) {
                    Ok(val) => {
                        this.commit_tx()?;
                        Ok(val)
                    }
                    Err(err) => {
                        let _ = this.rollback_tx();
                        Err(err)
                    }
                }
            })();
            this.in_tx.store(false, Ordering::Relaxed);
            res
        });

        // Raw SQL escape hatches
        methods.add_method("exec", |_, this, (sql, params): (String, Option<Table>)| {
            let p = lua_table_to_sql_params(params)?;
            this.exec_sql(&sql, &p)
        });

        methods.add_method(
            "query",
            |lua, this, (sql, params): (String, Option<Table>)| {
                let p = lua_table_to_sql_params(params)?;
                this.query_rows(lua, &sql, &p)
            },
        );

        methods.add_method(
            "query_one",
            |lua, this, (sql, params): (String, Option<Table>)| {
                let p = lua_table_to_sql_params(params)?;
                let rows = this.query_rows(lua, &sql, &p)?;
                if rows.raw_len() == 0 {
                    Ok(Value::Nil)
                } else {
                    rows.raw_get::<Value>(1)
                }
            },
        );

        methods.add_method("close", |_, this, ()| this.close());
    }
}
