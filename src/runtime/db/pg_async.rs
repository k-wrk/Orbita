//! PostgreSQL statements that let the VM run other requests while the database works.
//!
//! A request handler is a coroutine driven by `call_async`. A statement that waits on a channel holds the
//! worker's whole VM until the answer comes; one that awaits lets the coroutine yield, so the next request
//! runs in the meantime. That only works where the caller may yield: not inside `db:transaction` (it runs
//! its function from Rust, so the whole transaction stays on one connection, start to finish), and not in a
//! script that runs without an async driver (the CLI, migrations). There the statement blocks, as before.
use super::*;
use mlua::ObjectLike;

/// A copy of the connection handle, taken without keeping the userdata borrowed: the borrow is the short
/// scoped kind a synchronous method takes, so it also works inside `db:transaction`.
pub(super) fn db_handle(ud: &AnyUserData) -> LuaResult<OrbDb> {
    ud.borrow_scoped::<OrbDb, _>(|db| db.clone())
}

/// The first row of a result, or nil.
pub(super) fn first_row(rows: Table) -> LuaResult<Value> {
    if rows.raw_len() == 0 {
        Ok(Value::Nil)
    } else {
        rows.raw_get::<Value>(1)
    }
}

/// `db.exec`, `db.query` and `db.query_one`: a Lua function that asks, in its own frame, whether it may
/// yield, and runs the yielding statement if so and the blocking one if not. The question has to be asked
/// from Lua: Rust code that calls into Lua always sits behind a C boundary, where nothing may yield.
/// Other names are not ours and answer nil, so the userdata's own methods are found first.
pub(super) fn dispatcher(lua: &Lua, this: &AnyUserData, key: &str) -> LuaResult<Value> {
    let name = match key {
        "exec" => "exec",
        "query" => "query",
        "query_one" => "query_one",
        _ => return Ok(Value::Nil),
    };
    const REGISTRY_KEY: &str = "ob:db:dispatch";
    let cache: Table = match lua.named_registry_value::<Value>(REGISTRY_KEY)? {
        Value::Table(t) => t,
        _ => {
            let t = lua.create_table()?;
            lua.set_named_registry_value(REGISTRY_KEY, t.clone())?;
            t
        }
    };
    if let Value::Function(f) = cache.raw_get::<Value>(name)? {
        return Ok(Value::Function(f));
    }
    let sync: Function = this.get(format!("__{name}_sync"))?;
    let asynchronous: Function = this.get(format!("__{name}_async"))?;
    let make: Function = lua
        .load(
            "local isyieldable = coroutine.isyieldable\n\
             return function(sync, async)\n\
               return function(...)\n\
                 if isyieldable() then return async(...) end\n\
                 return sync(...)\n\
               end\n\
             end",
        )
        .eval()?;
    let f: Function = make.call((sync, asynchronous))?;
    cache.raw_set(name, f.clone())?;
    Ok(Value::Function(f))
}

/// The rows of a PostgreSQL answer as a Lua list of tables.
#[cfg(feature = "postgres")]
pub(super) fn pg_rows_to_table(lua: &Lua, rows: &[postgres::Row]) -> LuaResult<Table> {
    let result = lua.create_table()?;
    for (row_idx, row) in rows.iter().enumerate() {
        let cols = row.columns();
        let row_tbl = lua.create_table_with_capacity(0, cols.len())?;
        for (ci, col) in cols.iter().enumerate() {
            row_tbl.raw_set(col.name(), pg_row_value_to_lua(lua, row, ci)?)?;
        }
        result.raw_set(row_idx + 1, row_tbl)?;
    }
    Ok(result)
}

impl OrbDb {
    /// The pool, when this is a PostgreSQL connection and the caller may yield outside a transaction.
    #[cfg(feature = "postgres")]
    fn awaiting_driver(&self) -> Option<Arc<PgDriver>> {
        match self.backend.as_ref() {
            DbBackend::Postgres { driver } if !self.in_tx.load(Ordering::Relaxed) => {
                Some(driver.clone())
            }
            _ => None,
        }
    }

    /// `Some(rows)` when the statement ran by awaiting; `None` when the caller must use the blocking path.
    pub(super) async fn query_rows_awaiting(
        &self,
        lua: &Lua,
        sql: &str,
        params: &[SqlValue],
    ) -> LuaResult<Option<Table>> {
        #[cfg(feature = "postgres")]
        if let Some(driver) = self.awaiting_driver() {
            let pg_sql = rewrite_pg_placeholders(sql);
            let (tx, rx) = tokio::sync::oneshot::channel();
            driver
                .send(
                    driver.slot(false),
                    PgCmd::Query {
                        sql: pg_sql.clone(),
                        params: params.to_vec(),
                        reply: PgReply::Awaiting(tx),
                    },
                )
                .map_err(mlua::Error::RuntimeError)?;
            let rows = driver.wait_async(rx).await.map_err(|e| {
                mlua::Error::RuntimeError(format!("ob:db postgres query: {e} (SQL: {pg_sql})"))
            })?;
            return pg_rows_to_table(lua, &rows).map(Some);
        }
        let _ = (lua, sql, params);
        Ok(None)
    }

    /// `Some(affected rows)` when the statement ran by awaiting; `None` when the caller must block.
    pub(super) async fn exec_awaiting(
        &self,
        lua: &Lua,
        sql: &str,
        params: &[SqlValue],
    ) -> LuaResult<Option<usize>> {
        #[cfg(feature = "postgres")]
        if let Some(driver) = self.awaiting_driver() {
            let pg_sql = rewrite_pg_placeholders(sql);
            let (tx, rx) = tokio::sync::oneshot::channel();
            driver
                .send(
                    driver.slot(false),
                    PgCmd::Execute {
                        sql: pg_sql.clone(),
                        params: params.to_vec(),
                        reply: PgReply::Awaiting(tx),
                    },
                )
                .map_err(mlua::Error::RuntimeError)?;
            let n = driver.wait_async(rx).await.map_err(|e| {
                mlua::Error::RuntimeError(format!("ob:db postgres exec: {e} (SQL: {pg_sql})"))
            })?;
            return Ok(Some(n as usize));
        }
        let _ = (lua, sql, params);
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permissions::Permissions;
    use crate::runtime::OrbRuntime;

    fn runtime(tag: &str) -> OrbRuntime {
        let dir = std::env::temp_dir().join(format!("ob_pg_async_{tag}"));
        std::fs::create_dir_all(&dir).unwrap();
        OrbRuntime::new(dir, Permissions::allow_all(), None, vec![]).unwrap()
    }

    #[test]
    fn a_connection_can_be_shared_between_requests() {
        fn assert_sync<T: Sync>() {}
        assert_sync::<OrbDb>();
    }

    #[tokio::test]
    async fn statements_work_inside_a_transaction_and_after_one_that_failed() {
        let rt = runtime("tx");
        rt.eval_source(
            r#"
            local db = require("ob:db").connect(":memory:")
            db:exec("CREATE TABLE t (n INTEGER)")
            db:transaction(function() db:exec("INSERT INTO t VALUES (1)") end)
            local ok = pcall(function()
                db:transaction(function() db:exec("INSERT INTO t VALUES (2)"); error("x") end)
            end)
            assert(not ok)
            db:exec("INSERT INTO t VALUES (3)")
            local rows = db:query("SELECT n FROM t ORDER BY n")
            assert(#rows == 2 and rows[1].n == 1 and rows[2].n == 3)
            assert(db:query_one("SELECT n FROM t WHERE n = 3").n == 3)
            assert(db:query_one("SELECT n FROM t WHERE n = 9") == nil)
        "#,
            "@pg_async_tx",
        )
        .await
        .unwrap();
    }

    /// Two requests in one VM overlap their waits on PostgreSQL
    /// (`ORBITA_TEST_PG_URL=postgres://user:pw@127.0.0.1:5432/db`).
    #[tokio::test]
    async fn requests_overlap_while_the_database_works() {
        let Ok(url) = std::env::var("ORBITA_TEST_PG_URL") else {
            return;
        };
        let rt = runtime("overlap");
        rt.eval_source(
            &format!(
                r#"
                local db = require("ob:db").connect("{url}")
                function slow() return db:query("SELECT pg_sleep(0.4) AS s, 1 AS one") end
                assert(#slow() == 1)
            "#
            ),
            "@pg_async_overlap",
        )
        .await
        .unwrap();
        let slow: Function = rt.lua().globals().get("slow").unwrap();
        let started = std::time::Instant::now();
        let (a, b, c) = tokio::join!(
            slow.call_async::<Table>(()),
            slow.call_async::<Table>(()),
            slow.call_async::<Table>(())
        );
        let took = started.elapsed();
        assert!(a.is_ok() && b.is_ok() && c.is_ok());
        assert!(
            took < std::time::Duration::from_millis(900),
            "three 0.4 s statements took {took:?}: they ran one after another"
        );
    }
}
