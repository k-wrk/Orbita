use super::*;
use crate::runtime::db::lua_table_to_sql_params;
use crate::runtime::sqlite_core::{run_cached_query, uses_writer};

// ============================================================================
// orb:sqlite (rusqlite bundled — prepared statement cache + WAL reader pool)
// ============================================================================

pub(super) struct SqliteDb {
    pub(super) conn: Arc<Mutex<Option<Connection>>>,
    pub(super) readers: Arc<Vec<Mutex<Connection>>>,
    pub(super) reader_idx: Arc<AtomicUsize>,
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
                .ok_or_else(|| mlua::Error::RuntimeError("sqlite connection closed".to_string()))?;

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

                if !this.readers.is_empty() && !uses_writer(&sql) {
                    let idx = this.reader_idx.fetch_add(1, Ordering::Relaxed) % this.readers.len();
                    let guard = this.readers[idx].lock().map_err(|_| {
                        mlua::Error::RuntimeError("sqlite reader lock poisoned".to_string())
                    })?;
                    return run_cached_query(lua, &guard, &sql, &sql_params, "ob:sqlite");
                }

                let guard = this
                    .conn
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("sqlite lock poisoned".to_string()))?;
                let conn = guard.as_ref().ok_or_else(|| {
                    mlua::Error::RuntimeError("sqlite connection closed".to_string())
                })?;

                run_cached_query(lua, conn, &sql, &sql_params, "ob:sqlite")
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
