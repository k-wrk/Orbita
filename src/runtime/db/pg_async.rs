//! PostgreSQL statements that let the VM run other requests while the database works.
//!
//! A request handler is a coroutine driven by `call_async`. A statement that waits on a channel holds the
//! worker's whole VM until the answer comes; one that awaits lets the coroutine yield, so the next request
//! runs in the meantime. That only works where the caller may yield: not inside `db:transaction` (it runs
//! its function from Rust, so the whole transaction stays on one connection, start to finish), and not in a
//! script that runs without an async driver (the CLI, migrations). There the statement blocks, as before.
use super::*;
use mlua::ObjectLike;

/// A copy of a handle (the connection, a table, a query builder), taken without keeping the userdata
/// borrowed: the borrow is the short scoped kind a synchronous method takes, so it also works inside
/// `db:transaction`, and no other request is locked out while this one waits.
pub(super) fn handle<T: Clone + 'static>(ud: &AnyUserData) -> LuaResult<T> {
    ud.borrow_scoped::<T, _>(|h| h.clone())
}

/// The first row of a result, or nil.
pub(super) fn first_row(rows: Table) -> LuaResult<Value> {
    if rows.raw_len() == 0 {
        Ok(Value::Nil)
    } else {
        rows.raw_get::<Value>(1)
    }
}

/// The method `key` of a handle that touches the database, if it is one of `names`. Each of those is
/// registered as `__name(self, yieldable, ...)`; what the script sees as `name` is a Lua function that
/// asks, in its own frame, whether it may yield, and passes the answer on. The question has to be asked
/// from Lua: Rust code that calls into Lua always sits behind a C boundary, where nothing may yield.
/// Other keys answer nil, so the userdata's own methods are found first.
pub(super) fn dispatcher(
    lua: &Lua,
    this: &AnyUserData,
    kind: &str,
    names: &[&str],
    key: &str,
) -> LuaResult<Value> {
    if !names.contains(&key) {
        return Ok(Value::Nil);
    }
    let slot = format!("{kind}:{key}");
    const REGISTRY_KEY: &str = "ob:db:dispatch";
    let cache: Table = match lua.named_registry_value::<Value>(REGISTRY_KEY)? {
        Value::Table(t) => t,
        _ => {
            let t = lua.create_table()?;
            lua.set_named_registry_value(REGISTRY_KEY, t.clone())?;
            t
        }
    };
    if let Value::Function(f) = cache.raw_get::<Value>(slot.as_str())? {
        return Ok(Value::Function(f));
    }
    let inner: Function = this.get(format!("__{key}"))?;
    let make: Function = lua
        .load(
            "local isyieldable = coroutine.isyieldable\n\
             return function(f)\n\
               return function(self, ...)\n\
                 return f(self, isyieldable(), ...)\n\
               end\n\
             end",
        )
        .eval()?;
    let f: Function = make.call(inner)?;
    cache.raw_set(slot.as_str(), f.clone())?;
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

impl OrbDb {
    /// Rows of a query. `yieldable`: the caller may yield, so a PostgreSQL statement is awaited.
    pub(super) async fn rows(
        &self,
        lua: &Lua,
        yieldable: bool,
        sql: &str,
        params: &[SqlValue],
    ) -> LuaResult<Table> {
        if yieldable && let Some(rows) = self.query_rows_awaiting(lua, sql, params).await? {
            return Ok(rows);
        }
        self.query_rows(lua, sql, params)
    }

    /// Rows changed by a statement.
    pub(super) async fn run(
        &self,
        lua: &Lua,
        yieldable: bool,
        sql: &str,
        params: &[SqlValue],
    ) -> LuaResult<usize> {
        if yieldable && let Some(n) = self.exec_awaiting(lua, sql, params).await? {
            return Ok(n);
        }
        self.exec_sql(sql, params)
    }

    /// The id a new row got.
    pub(super) async fn insert(
        &self,
        yieldable: bool,
        sql: &str,
        params: &[SqlValue],
        pk_col: &str,
    ) -> LuaResult<i64> {
        #[cfg(feature = "postgres")]
        if yieldable && let Some(driver) = self.awaiting_driver() {
            let pg_sql = format!("{} RETURNING {pk_col}", rewrite_pg_placeholders(sql));
            let (tx, rx) = tokio::sync::oneshot::channel();
            driver
                .send(
                    driver.slot(false),
                    PgCmd::QueryOne {
                        sql: pg_sql.clone(),
                        params: params.to_vec(),
                        reply: PgReply::Awaiting(tx),
                    },
                )
                .map_err(mlua::Error::RuntimeError)?;
            let row = driver.wait_async(rx).await.map_err(|e| {
                mlua::Error::RuntimeError(format!("ob:db postgres insert: {e} (SQL: {pg_sql})"))
            })?;
            return Ok(match row {
                Some(row) => row
                    .try_get::<_, i64>(0)
                    .or_else(|_| row.try_get::<_, i32>(0).map(i64::from))
                    .unwrap_or(0),
                None => 0,
            });
        }
        let _ = yieldable;
        self.exec_insert_id(sql, params, pk_col)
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

    /// The table and builder methods give the same answers when awaited, in a handler, as when they block.
    #[tokio::test]
    async fn the_orm_works_awaited_on_postgres_and_blocking_on_sqlite() {
        let mut targets = vec![":memory:".to_string()];
        if let Ok(url) = std::env::var("ORBITA_TEST_PG_URL") {
            targets.push(url);
        }
        for (n, target) in targets.iter().enumerate() {
            let rt = runtime(&format!("orm{n}"));
            let src = format!(
                r#"
                local dbm = require("ob:db")
                local db = dbm.connect("{target}")
                db:exec("DROP TABLE IF EXISTS orm_async_t")
                local T = db:table("orm_async_t", {{
                    id = dbm.integer():primary_key():auto_increment(),
                    name = dbm.text(),
                    n = dbm.integer(),
                }})
                db:create_tables(T)
                local function work()
                    local row = T:create({{ name = "a", n = 1 }})
                    assert(row.name == "a")
                    assert(T:find(row.id).n == 1)
                    assert(T:find_by({{ name = "a" }}).id == row.id)
                    assert(T:update(row.id, {{ n = 2 }}) == true)
                    assert(T:count() == 1 and T:exists({{ name = "a" }}))
                    assert(T:select():where("n", "=", 2):first().id == row.id)
                    assert(T:select():count() == 1 and #T:all() == 1)
                    T:update({{ n = 3 }}):where({{ name = "a" }}):exec()
                    assert(T:find(row.id).n == 3)
                    assert(T:toggle(row.id, "n") == true)
                    assert(T:destroy(row.id) == true)
                    assert(T:count() == 0)
                    T:insert({{ name = "b", n = 5 }})
                    T:delete():where({{ name = "b" }}):exec()
                    assert(T:count() == 0)
                    assert(T:find(999999) == nil)
                end
                work()
                db:transaction(work)
                function handler() work() end
            "#
            );
            rt.eval_source(&src, "@pg_async_orm").await.unwrap();
            let handler: Function = rt.lua().globals().get("handler").unwrap();
            // The same work again, as a coroutine that may yield (what a request handler is).
            handler.call_async::<()>(()).await.unwrap();
        }
    }
}
