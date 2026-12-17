//! The table and query-builder methods that reach the database: each one builds its SQL, then awaits the
//! statement (see `pg_async`), so a request handler that calls `Users:find(id)` lets other requests run
//! while PostgreSQL answers. Scripts reach them through `pg_async::dispatcher`.
use super::*;

const TABLE: &[&str] = &[
    "insert", "create", "find", "find_by", "all", "count", "exists", "destroy", "toggle", "update",
];
const QUERY: &[&str] = &["all", "first", "count"];
const EXEC: &[&str] = &["exec"];

fn total_of(rows: Table) -> LuaResult<i64> {
    if rows.raw_len() == 0 {
        return Ok(0);
    }
    let first: Table = rows.raw_get(1)?;
    Ok(first.get::<i64>("total").unwrap_or(0))
}

impl OrbTable {
    /// The SQL and parameters of `Tasks:insert(row)`.
    fn insert_parts(&self, row: Table) -> LuaResult<(String, Vec<SqlValue>)> {
        let mut cols = Vec::new();
        let mut placeholders = Vec::new();
        let mut params = Vec::new();
        for pair in row.pairs::<String, Value>() {
            let (k, v) = pair?;
            validate_ident(&k)?;
            cols.push(k);
            placeholders.push("?");
            params.push(lua_val_to_sql(v)?);
        }
        if cols.is_empty() {
            return Err(mlua::Error::RuntimeError(
                "ob:db insert requires at least one column".into(),
            ));
        }
        let sql = format!(
            "INSERT INTO {} ({}) VALUES ({})",
            self.name,
            cols.join(", "),
            placeholders.join(", ")
        );
        Ok((sql, params))
    }

    async fn insert_row(&self, y: bool, row: Table) -> LuaResult<i64> {
        let (sql, params) = self.insert_parts(row)?;
        self.db.insert(y, &sql, &params, &self.pk_col).await
    }
}

pub(super) fn table_index(lua: &Lua, this: &AnyUserData, key: &str) -> LuaResult<Value> {
    dispatcher(lua, this, "table", TABLE, key)
}

pub(super) fn query_index(lua: &Lua, this: &AnyUserData, key: &str) -> LuaResult<Value> {
    dispatcher(lua, this, "query", QUERY, key)
}

pub(super) fn update_index(lua: &Lua, this: &AnyUserData, key: &str) -> LuaResult<Value> {
    dispatcher(lua, this, "update", EXEC, key)
}

pub(super) fn delete_index(lua: &Lua, this: &AnyUserData, key: &str) -> LuaResult<Value> {
    dispatcher(lua, this, "delete", EXEC, key)
}

pub(super) fn table_methods<M: UserDataMethods<OrbTable>>(methods: &mut M) {
    // Tasks:insert({ title = "..." }) -> id
    methods.add_async_function(
        "__insert",
        |_, (ud, y, row): (AnyUserData, bool, Table)| async move {
            let this: OrbTable = handle(&ud)?;
            this.insert_row(y, row).await
        },
    );

    // Tasks:create({ title = "..." }) -> the row
    methods.add_async_function(
        "__create",
        |lua, (ud, y, row): (AnyUserData, bool, Table)| async move {
            let this: OrbTable = handle(&ud)?;
            let id = this.insert_row(y, row).await?;
            let sql = format!(
                "SELECT * FROM {} WHERE {} = ? LIMIT 1",
                this.name, this.pk_col
            );
            first_row(
                this.db
                    .rows(&lua, y, &sql, &[SqlValue::Integer(id)])
                    .await?,
            )
        },
    );

    // Tasks:find(id) -> row | nil
    methods.add_async_function(
        "__find",
        |lua, (ud, y, id): (AnyUserData, bool, Value)| async move {
            let this: OrbTable = handle(&ud)?;
            let sql = format!(
                "SELECT * FROM {} WHERE {} = ? LIMIT 1",
                this.name, this.pk_col
            );
            let params = [lua_val_to_sql(id)?];
            match this.db.rows(&lua, y, &sql, &params).await {
                Ok(rows) => first_row(rows),
                // PostgreSQL refuses text where the key is an integer (`/items/abc`): no such row,
                // the same answer SQLite and MySQL give, not an error of the query.
                Err(e) if e.to_string().contains("cannot be used as one") => Ok(Value::Nil),
                Err(e) => Err(e),
            }
        },
    );

    // Tasks:find_by({ email = "..." }) -> row | nil
    methods.add_async_function(
        "__find_by",
        |lua, (ud, y, filters): (AnyUserData, bool, Table)| async move {
            let this: OrbTable = handle(&ud)?;
            let (where_sql, params) = build_where_from_table(&filters)?;
            let sql = if where_sql.is_empty() {
                format!("SELECT * FROM {} LIMIT 1", this.name)
            } else {
                format!("SELECT * FROM {} WHERE {where_sql} LIMIT 1", this.name)
            };
            first_row(this.db.rows(&lua, y, &sql, &params).await?)
        },
    );

    // Tasks:all() -> { row, ... }
    methods.add_async_function("__all", |lua, (ud, y): (AnyUserData, bool)| async move {
        let this: OrbTable = handle(&ud)?;
        let sql = format!("SELECT * FROM {}", this.name);
        this.db.rows(&lua, y, &sql, &[]).await
    });

    // Tasks:count({ done = 0 }?) -> number
    methods.add_async_function(
        "__count",
        |lua, (ud, y, filters): (AnyUserData, bool, Option<Table>)| async move {
            let this: OrbTable = handle(&ud)?;
            let (where_sql, params) = match filters {
                Some(f) => build_where_from_table(&f)?,
                None => (String::new(), Vec::new()),
            };
            let sql = if where_sql.is_empty() {
                format!("SELECT COUNT(*) as total FROM {}", this.name)
            } else {
                format!(
                    "SELECT COUNT(*) as total FROM {} WHERE {where_sql}",
                    this.name
                )
            };
            total_of(this.db.rows(&lua, y, &sql, &params).await?)
        },
    );

    // Tasks:exists({ email = "..." }) -> boolean
    methods.add_async_function(
        "__exists",
        |lua, (ud, y, filters): (AnyUserData, bool, Option<Table>)| async move {
            let this: OrbTable = handle(&ud)?;
            let (where_sql, params) = match filters {
                Some(f) => build_where_from_table(&f)?,
                None => (String::new(), Vec::new()),
            };
            let sql = if where_sql.is_empty() {
                format!("SELECT 1 FROM {} LIMIT 1", this.name)
            } else {
                format!("SELECT 1 FROM {} WHERE {where_sql} LIMIT 1", this.name)
            };
            Ok(this.db.rows(&lua, y, &sql, &params).await?.raw_len() > 0)
        },
    );

    // Tasks:destroy(id) -> boolean (deletes directly by primary key)
    methods.add_async_function(
        "__destroy",
        |lua, (ud, y, id): (AnyUserData, bool, Value)| async move {
            let this: OrbTable = handle(&ud)?;
            let sql = format!("DELETE FROM {} WHERE {} = ?", this.name, this.pk_col);
            let changed = this.db.run(&lua, y, &sql, &[lua_val_to_sql(id)?]).await?;
            Ok(changed > 0)
        },
    );

    // Tasks:toggle(id, "done") -> boolean (flips a column between 0 and 1)
    methods.add_async_function(
        "__toggle",
        |lua, (ud, y, id, col): (AnyUserData, bool, Value, String)| async move {
            let this: OrbTable = handle(&ud)?;
            validate_ident(&col)?;
            let sql = format!(
                "UPDATE {} SET {col} = CASE WHEN {col} = 1 THEN 0 ELSE 1 END WHERE {} = ?",
                this.name, this.pk_col
            );
            let changed = this.db.run(&lua, y, &sql, &[lua_val_to_sql(id)?]).await?;
            Ok(changed > 0)
        },
    );

    // - Tasks:update(id, { done = 1 }) -> boolean (updates directly by primary key)
    // - Tasks:update({ done = 1 }) -> UpdateBuilder (for `:where(...):exec()`)
    methods.add_async_function(
        "__update",
        |lua, (ud, y, first, second): (AnyUserData, bool, Value, Option<Table>)| async move {
            let this: OrbTable = handle(&ud)?;
            if let Some(values) = second {
                let (sets, mut params) = set_clauses(&values)?;
                params.push(lua_val_to_sql(first)?);
                let sql = format!(
                    "UPDATE {} SET {} WHERE {} = ?",
                    this.name,
                    sets.join(", "),
                    this.pk_col
                );
                let changed = this.db.run(&lua, y, &sql, &params).await?;
                return Ok(Value::Boolean(changed > 0));
            }
            let Value::Table(values) = first else {
                return Err(mlua::Error::RuntimeError(
                    "ob:db update expects (table) or (id, table)".into(),
                ));
            };
            let (sets, set_params) = set_clauses(&values)?;
            let builder = lua.create_userdata(UpdateBuilder {
                state: Arc::new(Mutex::new(UpdateState {
                    db: this.db.clone(),
                    table: this.name.clone(),
                    sets,
                    set_params,
                    wheres: Vec::new(),
                    where_params: Vec::new(),
                })),
            })?;
            Ok(Value::UserData(builder))
        },
    );
}

/// `col = ?` clauses and their values, from the table of a `:update`.
fn set_clauses(values: &Table) -> LuaResult<(Vec<String>, Vec<SqlValue>)> {
    let mut sets = Vec::new();
    let mut params = Vec::new();
    for pair in values.pairs::<String, Value>() {
        let (k, v) = pair?;
        validate_ident(&k)?;
        sets.push(format!("{k} = ?"));
        params.push(lua_val_to_sql(v)?);
    }
    if sets.is_empty() {
        return Err(mlua::Error::RuntimeError(
            "ob:db update requires at least one column".into(),
        ));
    }
    Ok((sets, params))
}

pub(super) fn query_methods<M: UserDataMethods<QueryBuilder>>(methods: &mut M) {
    methods.add_async_function("__all", |lua, (ud, y): (AnyUserData, bool)| async move {
        let qb: QueryBuilder = handle(&ud)?;
        let (sql, params) = qb.build_select_sql(None);
        let db = qb.state.lock().unwrap().db.clone();
        db.rows(&lua, y, &sql, &params).await
    });

    methods.add_async_function("__first", |lua, (ud, y): (AnyUserData, bool)| async move {
        let qb: QueryBuilder = handle(&ud)?;
        let (sql, params) = qb.build_select_sql(Some(1));
        let db = qb.state.lock().unwrap().db.clone();
        first_row(db.rows(&lua, y, &sql, &params).await?)
    });

    methods.add_async_function("__count", |lua, (ud, y): (AnyUserData, bool)| async move {
        let qb: QueryBuilder = handle(&ud)?;
        let (sql, params, db) = {
            let st = qb.state.lock().unwrap();
            let mut s = format!("SELECT COUNT(*) as total FROM {}", st.table);
            if !st.wheres.is_empty() {
                s.push_str(" WHERE ");
                s.push_str(&st.wheres.join(" AND "));
            }
            (s, st.params.clone(), st.db.clone())
        };
        total_of(db.rows(&lua, y, &sql, &params).await?)
    });
}

pub(super) fn update_methods<M: UserDataMethods<UpdateBuilder>>(methods: &mut M) {
    methods.add_async_function("__exec", |lua, (ud, y): (AnyUserData, bool)| async move {
        let ub: UpdateBuilder = handle(&ud)?;
        let (sql, params, db) = {
            let st = ub.state.lock().unwrap();
            let mut sql = format!("UPDATE {} SET {}", st.table, st.sets.join(", "));
            if !st.wheres.is_empty() {
                sql.push_str(" WHERE ");
                sql.push_str(&st.wheres.join(" AND "));
            }
            let mut all_params = st.set_params.clone();
            all_params.extend(st.where_params.clone());
            (sql, all_params, st.db.clone())
        };
        db.run(&lua, y, &sql, &params).await
    });
}

pub(super) fn delete_methods<M: UserDataMethods<DeleteBuilder>>(methods: &mut M) {
    methods.add_async_function("__exec", |lua, (ud, y): (AnyUserData, bool)| async move {
        let dbd: DeleteBuilder = handle(&ud)?;
        let (sql, params, db) = {
            let st = dbd.state.lock().unwrap();
            let mut sql = format!("DELETE FROM {}", st.table);
            if !st.wheres.is_empty() {
                sql.push_str(" WHERE ");
                sql.push_str(&st.wheres.join(" AND "));
            }
            (sql, st.where_params.clone(), st.db.clone())
        };
        db.run(&lua, y, &sql, &params).await
    });
}
