//! MySQL statements that let the VM run other requests while the database works.
//!
//! The same idea as `pg_async`: a request handler is a coroutine, and a statement that waits on the
//! network must not hold the worker's whole VM. The `mysql` crate is blocking, so each statement runs on
//! a blocking thread (`spawn_blocking`) and the coroutine awaits the answer; the pool of the crate hands
//! each thread its own connection. Inside `db:transaction` the statements keep using the one connection
//! of the transaction, start to finish, and block as before (the transaction runs its function from Rust,
//! where nothing may yield).
use super::*;

impl OrbDb {
    /// The pool, when this is a MySQL connection and the statement may run outside a transaction.
    #[cfg(feature = "mysql")]
    fn awaiting_mysql(&self) -> LuaResult<Option<mysql::Pool>> {
        let DbBackend::Mysql { pool, .. } = self.backend.as_ref() else {
            return Ok(None);
        };
        if self.in_tx.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let guard = pool
            .lock()
            .map_err(|_| mlua::Error::RuntimeError("ob:db mysql lock poisoned".into()))?;
        guard
            .as_ref()
            .cloned()
            .map(Some)
            .ok_or_else(|| mlua::Error::RuntimeError("ob:db connection is closed".into()))
    }

    /// Rows of a query, awaited. `None` when the statement must run on the blocking path.
    #[cfg(feature = "mysql")]
    pub(super) async fn mysql_rows_awaiting(
        &self,
        lua: &Lua,
        sql: &str,
        params: &[SqlValue],
    ) -> LuaResult<Option<Table>> {
        let Some(pool) = self.awaiting_mysql()? else {
            return Ok(None);
        };
        let my_params: Vec<mysql::Value> = params.iter().map(sql_value_to_mysql).collect();
        let text = sql.to_string();
        let rows = run_blocking(move || {
            use mysql::prelude::Queryable;
            let mut c = pool
                .get_conn()
                .map_err(|e| format!("ob:db mysql get_conn: {e}"))?;
            c.exec::<mysql::Row, _, _>(&text, mysql::Params::Positional(my_params))
                .map_err(|e| format!("ob:db mysql query: {e} (SQL: {text})"))
        })
        .await?;
        mysql_rows_to_table(lua, rows).map(Some)
    }

    /// Rows changed by a statement, awaited. `None` when the statement must run on the blocking path.
    #[cfg(feature = "mysql")]
    pub(super) async fn mysql_exec_awaiting(
        &self,
        sql: &str,
        params: &[SqlValue],
    ) -> LuaResult<Option<usize>> {
        let Some(pool) = self.awaiting_mysql()? else {
            return Ok(None);
        };
        let my_params: Vec<mysql::Value> = params.iter().map(sql_value_to_mysql).collect();
        let text = sql.to_string();
        let changed = run_blocking(move || {
            use mysql::prelude::Queryable;
            let mut c = pool
                .get_conn()
                .map_err(|e| format!("ob:db mysql get_conn: {e}"))?;
            c.exec_drop(&text, mysql::Params::Positional(my_params))
                .map_err(|e| format!("ob:db mysql exec: {e} (SQL: {text})"))?;
            Ok(c.affected_rows() as usize)
        })
        .await?;
        Ok(Some(changed))
    }

    /// The id a new row got, awaited. `None` when the statement must run on the blocking path.
    #[cfg(feature = "mysql")]
    pub(super) async fn mysql_insert_awaiting(
        &self,
        sql: &str,
        params: &[SqlValue],
    ) -> LuaResult<Option<i64>> {
        let Some(pool) = self.awaiting_mysql()? else {
            return Ok(None);
        };
        let my_params: Vec<mysql::Value> = params.iter().map(sql_value_to_mysql).collect();
        let text = sql.to_string();
        let id = run_blocking(move || {
            use mysql::prelude::Queryable;
            let mut c = pool
                .get_conn()
                .map_err(|e| format!("ob:db mysql get_conn: {e}"))?;
            c.exec_drop(&text, mysql::Params::Positional(my_params))
                .map_err(|e| format!("ob:db mysql insert: {e}"))?;
            Ok(c.last_insert_id() as i64)
        })
        .await?;
        Ok(Some(id))
    }
}

/// Runs a blocking statement on a blocking thread and awaits it; the error text is already complete.
#[cfg(feature = "mysql")]
async fn run_blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> LuaResult<T> {
    match tokio::task::spawn_blocking(f).await {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(e)) => Err(mlua::Error::RuntimeError(e)),
        Err(e) => Err(mlua::Error::RuntimeError(format!(
            "ob:db mysql statement did not finish: {e}"
        ))),
    }
}

/// The rows of a MySQL answer as a Lua list of tables.
#[cfg(feature = "mysql")]
pub(super) fn mysql_rows_to_table(lua: &Lua, rows: Vec<mysql::Row>) -> LuaResult<Table> {
    let result = lua.create_table()?;
    for (row_idx, row) in rows.into_iter().enumerate() {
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
