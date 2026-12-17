use super::*;
use mlua::MetaMethod;

// ============================================================================
// Database connection (OrbDb — SQLite, PostgreSQL, MySQL)
// ============================================================================

pub(super) enum DbBackend {
    Sqlite {
        conn: Arc<Mutex<Option<Connection>>>,
        readers: Arc<Vec<Mutex<Connection>>>,
        reader_idx: Arc<AtomicUsize>,
    },
    #[cfg(feature = "postgres")]
    Postgres { driver: Arc<PgDriver> },
    #[cfg(feature = "mysql")]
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
        #[cfg(feature = "postgres")]
        DbDialect::Postgres => {
            perms
                .check_net(target)
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            let (url, pool_size) = split_pool_size(target);
            let driver = PgDriver::spawn(&url, pool_size)
                .map_err(|e| mlua::Error::RuntimeError(format!("ob:db postgres connect: {e}")))?;
            Ok(OrbDb {
                backend: Arc::new(DbBackend::Postgres {
                    driver: Arc::new(driver),
                }),
                dialect: DbDialect::Postgres,
                in_tx: Arc::new(AtomicBool::new(false)),
            })
        }
        #[cfg(not(feature = "postgres"))]
        DbDialect::Postgres => Err(mlua::Error::RuntimeError(
            "ob:db PostgreSQL backend is not enabled in this build (rebuild with --features postgres)"
                .into(),
        )),
        #[cfg(feature = "mysql")]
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
        #[cfg(not(feature = "mysql"))]
        DbDialect::Mysql => Err(mlua::Error::RuntimeError(
            "ob:db MySQL backend is not enabled in this build (rebuild with --features mysql)"
                .into(),
        )),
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

#[cfg(feature = "mysql")]
pub(super) fn sql_value_to_mysql(v: &SqlValue) -> mysql::Value {
    match v {
        SqlValue::Null => mysql::Value::NULL,
        SqlValue::Integer(n) => mysql::Value::Int(*n),
        SqlValue::Real(f) => mysql::Value::Double(*f),
        SqlValue::Text(s) => mysql::Value::Bytes(s.as_bytes().to_vec()),
        SqlValue::Blob(b) => mysql::Value::Bytes(b.clone()),
    }
}

#[cfg(feature = "mysql")]
pub(super) fn mysql_val_to_lua(
    lua: &Lua,
    val: mysql::Value,
    column: mysql::consts::ColumnType,
) -> LuaResult<Value> {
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
        // DATE, DATETIME and TIMESTAMP columns, and TIME, as the text a person would type.
        mysql::Value::Date(y, mo, d, h, mi, s, us) => {
            use mysql::consts::ColumnType::{MYSQL_TYPE_DATE, MYSQL_TYPE_NEWDATE};
            let text = if matches!(column, MYSQL_TYPE_DATE | MYSQL_TYPE_NEWDATE) {
                super::sql_text::format_date(y as i64, mo as u32, d as u32)
            } else {
                super::sql_text::format_datetime(
                    y as i64, mo as u32, d as u32, h as u32, mi as u32, s as u32, us,
                )
            };
            Value::String(lua.create_string(&text)?)
        }
        mysql::Value::Time(neg, days, h, mi, s, us) => {
            let hours = days * 24 + h as u32;
            let text = format!(
                "{}{}",
                if neg { "-" } else { "" },
                super::sql_text::format_time(hours, mi as u32, s as u32, us)
            );
            Value::String(lua.create_string(&text)?)
        }
    })
}

impl OrbDb {
    /// A cheap round trip, for `/_orbita/ready`.
    pub(super) fn ping(&self) -> Result<(), String> {
        match self.backend.as_ref() {
            DbBackend::Sqlite { conn, .. } => {
                let guard = conn
                    .lock()
                    .map_err(|_| "database lock poisoned".to_string())?;
                let c = guard
                    .as_ref()
                    .ok_or_else(|| "database connection is closed".to_string())?;
                c.query_row("SELECT 1", [], |_| Ok(()))
                    .map_err(|e| e.to_string())
            }
            #[cfg(any(feature = "postgres", feature = "mysql"))]
            _ => self
                .exec_sql("SELECT 1", &[])
                .map(|_| ())
                .map_err(|e| e.to_string()),
        }
    }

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
            #[cfg(feature = "postgres")]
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
                            reply: reply_tx.into(),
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
            #[cfg(feature = "mysql")]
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

    #[cfg_attr(not(feature = "postgres"), allow(unused_variables))]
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
            #[cfg(feature = "postgres")]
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
                            reply: reply_tx.into(),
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
            #[cfg(feature = "mysql")]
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
                    && !crate::runtime::sqlite_core::uses_writer(sql)
                {
                    let idx = reader_idx.fetch_add(1, Ordering::Relaxed) % readers.len();
                    let guard = readers[idx].lock().map_err(|_| {
                        mlua::Error::RuntimeError("ob:db reader lock poisoned".into())
                    })?;
                    return crate::runtime::sqlite_core::run_cached_query(
                        lua, &guard, sql, params, "ob:db",
                    );
                }
                let guard = conn
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("ob:db lock poisoned".into()))?;
                let c = guard.as_ref().ok_or_else(|| {
                    mlua::Error::RuntimeError("ob:db connection is closed".into())
                })?;
                crate::runtime::sqlite_core::run_cached_query(lua, c, sql, params, "ob:db")
            }
            #[cfg(feature = "postgres")]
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
                            reply: reply_tx.into(),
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
                pg_rows_to_table(lua, &rows)
            }
            #[cfg(feature = "mysql")]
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
                        row_tbl.raw_set(
                            name.as_ref(),
                            mysql_val_to_lua(lua, val, col.column_type())?,
                        )?;
                    }
                    result.raw_set(row_idx + 1, row_tbl)?;
                }
                Ok(result)
            }
        }
    }

    pub(super) fn begin_tx(&self) -> LuaResult<()> {
        #[cfg(feature = "mysql")]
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
        #[cfg(feature = "mysql")]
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
        #[cfg(feature = "mysql")]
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
            #[cfg(feature = "postgres")]
            DbBackend::Postgres { .. } => {
                // The driver thread is stopped when the backend is dropped.
            }
            #[cfg(feature = "mysql")]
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
            // Sorts the primary key first, then alphabetically, for deterministic DDL
            cols.sort_by(|a, b| {
                b.1.primary_key
                    .cmp(&a.1.primary_key)
                    .then_with(|| a.0.cmp(&b.0))
            });

            if collect::collecting() {
                collect::record(&name, &cols);
            }
            lua.create_userdata(OrbTable {
                db: this.clone(),
                name,
                pk_col,
                columns: Arc::new(cols),
            })
        });

        // db:create_tables(Users, Tasks, ...) — estilo Exposed SchemaUtils.create(...)
        methods.add_method("create_tables", |_, this, args: MultiValue| {
            if collect::collecting() {
                return Ok(());
            }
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
        methods.add_method("transaction", |lua, this, func: Function| {
            let outermost = !this.in_tx.load(Ordering::Relaxed);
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
            // Work queued with `after_transaction` (jobs for a broker) runs now, or is dropped.
            if outermost {
                super::access::finish_transaction(lua, res.is_ok())?;
            }
            res
        });

        // Raw SQL escape hatches
        // `exec`, `query` and `query_one` exist twice: one waits for the database holding the VM (`__x_sync`),
        // one yields while it waits (`__x_async`). `__index` hands out whichever fits the Lua frame that
        // calls (see `pg_async::dispatcher`). They take `self` as a plain argument and copy the handle out
        // of it at once: a method that held the userdata across an await would lock it for every other
        // request meanwhile.
        methods.add_function(
            "__exec_sync",
            |_lua, (this, sql, params): (AnyUserData, String, Option<Table>)| {
                let db = db_handle(&this)?;
                db.exec_sql(&sql, &lua_table_to_sql_params(params)?)
            },
        );
        methods.add_async_function(
            "__exec_async",
            |lua, (this, sql, params): (AnyUserData, String, Option<Table>)| async move {
                let db = db_handle(&this)?;
                let p = lua_table_to_sql_params(params)?;
                match db.exec_awaiting(&lua, &sql, &p).await? {
                    Some(n) => Ok(n),
                    None => db.exec_sql(&sql, &p),
                }
            },
        );

        methods.add_function(
            "__query_sync",
            |lua, (this, sql, params): (AnyUserData, String, Option<Table>)| {
                let db = db_handle(&this)?;
                db.query_rows(lua, &sql, &lua_table_to_sql_params(params)?)
            },
        );
        methods.add_async_function(
            "__query_async",
            |lua, (this, sql, params): (AnyUserData, String, Option<Table>)| async move {
                let db = db_handle(&this)?;
                let p = lua_table_to_sql_params(params)?;
                match db.query_rows_awaiting(&lua, &sql, &p).await? {
                    Some(rows) => Ok(rows),
                    None => db.query_rows(&lua, &sql, &p),
                }
            },
        );

        methods.add_function(
            "__query_one_sync",
            |lua, (this, sql, params): (AnyUserData, String, Option<Table>)| {
                let db = db_handle(&this)?;
                first_row(db.query_rows(lua, &sql, &lua_table_to_sql_params(params)?)?)
            },
        );
        methods.add_async_function(
            "__query_one_async",
            |lua, (this, sql, params): (AnyUserData, String, Option<Table>)| async move {
                let db = db_handle(&this)?;
                let p = lua_table_to_sql_params(params)?;
                let rows = match db.query_rows_awaiting(&lua, &sql, &p).await? {
                    Some(rows) => rows,
                    None => db.query_rows(&lua, &sql, &p)?,
                };
                first_row(rows)
            },
        );

        methods.add_meta_function(
            MetaMethod::Index,
            |lua, (this, key): (AnyUserData, String)| dispatcher(lua, &this, &key),
        );

        methods.add_method("close", |_, this, ()| this.close());
    }
}
