use super::*;

// ============================================================================
// Table (DAO + DSL entrypoints)
// ============================================================================

#[derive(Clone)]
pub(super) struct OrbTable {
    pub(super) db: OrbDb,
    pub(super) name: String,
    pub(super) pk_col: String,
    pub(super) columns: Arc<Vec<(String, ColumnSpec)>>,
}

impl OrbTable {
    pub(super) fn build_create_sql(&self) -> String {
        let dialect = self.db.dialect;
        let col_defs: Vec<String> = self
            .columns
            .iter()
            .map(|(name, spec)| spec.to_ddl_for(name, dialect))
            .collect();
        format!(
            "CREATE TABLE IF NOT EXISTS {} (\n  {}\n)",
            self.name,
            col_defs.join(",\n  ")
        )
    }

    pub(super) fn insert_row(&self, row: Table) -> LuaResult<i64> {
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
        self.db.exec_insert_id(&sql, &params, &self.pk_col)
    }
}

impl UserData for OrbTable {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("create_sql", |_, this, ()| Ok(this.build_create_sql()));

        // Tasks:table_name() -> "tasks"; Tasks:primary_key() -> "id"
        methods.add_method("table_name", |_, this, ()| Ok(this.name.clone()));
        methods.add_method("primary_key", |_, this, ()| Ok(this.pk_col.clone()));

        // Tasks:columns() -> { { name, type, primary_key, auto_increment, not_null, unique,
        // default, references } ... }: primary key first, then alphabetical (a Lua table keeps no
        // declaration order, so this is the one deterministic order). Lets tools (the admin, form
        // builders, serializers) work from the schema instead of repeating it.
        methods.add_method("columns", |lua, this, ()| {
            let list = lua.create_table()?;
            for (i, (name, spec)) in this.columns.iter().enumerate() {
                let col = lua.create_table()?;
                col.set("name", name.as_str())?;
                col.set("type", spec.sql_type.as_str())?;
                col.set("primary_key", spec.primary_key)?;
                col.set("auto_increment", spec.auto_increment)?;
                col.set("not_null", spec.not_null)?;
                col.set("unique", spec.unique)?;
                if let Some(d) = &spec.default_sql {
                    col.set("default", d.as_str())?;
                }
                if let Some((t, c)) = &spec.references {
                    col.set("references", format!("{t}.{c}"))?;
                }
                list.set(i + 1, col)?;
            }
            Ok(list)
        });

        methods.add_method("create_table", |_, this, ()| {
            if collect::collecting() {
                return Ok(());
            }
            let ddl = this.build_create_sql();
            this.db.exec_sql(&ddl, &[])?;
            Ok(())
        });

        // DAO: Tasks:insert({ title = "..." }) -> id
        methods.add_method("insert", |_, this, row: Table| {
            let id = this.insert_row(row)?;
            Ok(id)
        });

        // DAO: Tasks:create({ title = "..." }) -> row criada
        methods.add_method("create", |lua, this, row: Table| {
            let id = this.insert_row(row)?;
            let sql = format!(
                "SELECT * FROM {} WHERE {} = ? LIMIT 1",
                this.name, this.pk_col
            );
            let rows = this.db.query_rows(lua, &sql, &[SqlValue::Integer(id)])?;
            if rows.raw_len() == 0 {
                Ok(Value::Nil)
            } else {
                rows.raw_get::<Value>(1)
            }
        });

        // DAO: Tasks:find(id) -> row | nil
        methods.add_method("find", |lua, this, id: Value| {
            let sql = format!(
                "SELECT * FROM {} WHERE {} = ? LIMIT 1",
                this.name, this.pk_col
            );
            let rows = match this.db.query_rows(lua, &sql, &[lua_val_to_sql(id)?]) {
                Ok(rows) => rows,
                // PostgreSQL refuses text where the key is an integer (`/items/abc`): no such row,
                // the same answer SQLite and MySQL give, not an error of the query.
                Err(e) if e.to_string().contains("cannot be used as one") => return Ok(Value::Nil),
                Err(e) => return Err(e),
            };
            if rows.raw_len() == 0 {
                Ok(Value::Nil)
            } else {
                rows.raw_get::<Value>(1)
            }
        });

        // DAO: Tasks:find_by({ email = "..." }) -> row | nil
        methods.add_method("find_by", |lua, this, filters: Table| {
            let (where_sql, params) = build_where_from_table(&filters)?;
            let sql = if where_sql.is_empty() {
                format!("SELECT * FROM {} LIMIT 1", this.name)
            } else {
                format!("SELECT * FROM {} WHERE {where_sql} LIMIT 1", this.name)
            };
            let rows = this.db.query_rows(lua, &sql, &params)?;
            if rows.raw_len() == 0 {
                Ok(Value::Nil)
            } else {
                rows.raw_get::<Value>(1)
            }
        });

        // DAO: Tasks:all() -> { row, ... }
        methods.add_method("all", |lua, this, ()| {
            let sql = format!("SELECT * FROM {}", this.name);
            this.db.query_rows(lua, &sql, &[])
        });

        // DAO: Tasks:count({ done = 0 }?) -> number
        methods.add_method("count", |lua, this, filters: Option<Table>| {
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
            let rows = this.db.query_rows(lua, &sql, &params)?;
            if rows.raw_len() == 0 {
                return Ok(0i64);
            }
            let first: Table = rows.raw_get(1)?;
            Ok(first.get::<i64>("total").unwrap_or(0))
        });

        // ActiveRecord / Eloquent: Tasks:exists({ email = "..." }) -> boolean
        methods.add_method("exists", |lua, this, filters: Option<Table>| {
            let (where_sql, params) = match filters {
                Some(f) => build_where_from_table(&f)?,
                None => (String::new(), Vec::new()),
            };
            let sql = if where_sql.is_empty() {
                format!("SELECT 1 FROM {} LIMIT 1", this.name)
            } else {
                format!("SELECT 1 FROM {} WHERE {where_sql} LIMIT 1", this.name)
            };
            let rows = this.db.query_rows(lua, &sql, &params)?;
            Ok(rows.raw_len() > 0)
        });

        // ActiveRecord / Eloquent: Tasks:destroy(id) -> boolean (deletes directly by primary key)
        methods.add_method("destroy", |_, this, id: Value| {
            let sql = format!("DELETE FROM {} WHERE {} = ?", this.name, this.pk_col);
            let changed = this.db.exec_sql(&sql, &[lua_val_to_sql(id)?])?;
            Ok(changed > 0)
        });

        // ActiveRecord / Eloquent: Tasks:toggle(id, "done") -> boolean (alterna coluna 0 <-> 1)
        methods.add_method("toggle", |_, this, (id, col): (Value, String)| {
            validate_ident(&col)?;
            let sql = format!(
                "UPDATE {} SET {col} = CASE WHEN {col} = 1 THEN 0 ELSE 1 END WHERE {} = ?",
                this.name, this.pk_col
            );
            let changed = this.db.exec_sql(&sql, &[lua_val_to_sql(id)?])?;
            Ok(changed > 0)
        });

        // ActiveRecord / Eloquent: Tasks:where({ done = 0 }) -> QueryBuilder directly (shortcut without :select())
        methods.add_method("where", |lua, this, filters: Table| {
            let (clause, params) = build_where_from_table(&filters)?;
            let mut wheres = Vec::new();
            if !clause.is_empty() {
                wheres.push(clause);
            }
            lua.create_userdata(QueryBuilder {
                state: Arc::new(Mutex::new(QueryState {
                    db: this.db.clone(),
                    table: this.name.clone(),
                    columns: Vec::new(),
                    joins: Vec::new(),
                    wheres,
                    params,
                    order_by: Vec::new(),
                    limit: None,
                    offset: None,
                })),
            })
        });

        // DSL: Tasks:select({ "tasks.id", "users.name as author" }?) -> QueryBuilder
        methods.add_method("select", |lua, this, cols: Option<Table>| {
            let mut col_list = Vec::new();
            if let Some(tbl) = cols {
                let len = tbl.raw_len();
                for i in 1..=len {
                    let c: String = tbl.raw_get(i)?;
                    validate_select_col(&c)?;
                    col_list.push(c);
                }
            }
            lua.create_userdata(QueryBuilder {
                state: Arc::new(Mutex::new(QueryState {
                    db: this.db.clone(),
                    table: this.name.clone(),
                    columns: col_list,
                    joins: Vec::new(),
                    wheres: Vec::new(),
                    params: Vec::new(),
                    order_by: Vec::new(),
                    limit: None,
                    offset: None,
                })),
            })
        });

        // DSL + ActiveRecord:
        // - Tasks:update(id, { done = 1 }) -> boolean (updates directly by primary key)
        // - Tasks:update({ done = 1 }) -> UpdateBuilder (for `:where(...):exec()`)
        methods.add_method(
            "update",
            |lua, this, (first, second): (Value, Option<Table>)| {
                if let Some(values) = second {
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
                    params.push(lua_val_to_sql(first)?);
                    let sql = format!(
                        "UPDATE {} SET {} WHERE {} = ?",
                        this.name,
                        sets.join(", "),
                        this.pk_col
                    );
                    let changed = this.db.exec_sql(&sql, &params)?;
                    return Ok(Value::Boolean(changed > 0));
                }

                let Value::Table(values) = first else {
                    return Err(mlua::Error::RuntimeError(
                        "ob:db update expects (table) or (id, table)".into(),
                    ));
                };
                let mut sets = Vec::new();
                let mut set_params = Vec::new();
                for pair in values.pairs::<String, Value>() {
                    let (k, v) = pair?;
                    validate_ident(&k)?;
                    sets.push(format!("{k} = ?"));
                    set_params.push(lua_val_to_sql(v)?);
                }
                if sets.is_empty() {
                    return Err(mlua::Error::RuntimeError(
                        "ob:db update requires at least one column".into(),
                    ));
                }
                let ud = lua.create_userdata(UpdateBuilder {
                    state: Arc::new(Mutex::new(UpdateState {
                        db: this.db.clone(),
                        table: this.name.clone(),
                        sets,
                        set_params,
                        wheres: Vec::new(),
                        where_params: Vec::new(),
                    })),
                })?;
                Ok(Value::UserData(ud))
            },
        );

        // DSL: Tasks:delete() -> DeleteBuilder (`:where(...):exec()` runs it). Given an argument,
        // the caller almost certainly meant `destroy(id)`: building a delete that never runs would
        // silently remove nothing, so that is an error.
        methods.add_method("delete", |lua, this, args: mlua::Variadic<Value>| {
            if !args.is_empty() {
                return Err(mlua::Error::RuntimeError(
                    "delete() takes no arguments and only builds a query: use `destroy(id)` to remove a row, or `delete():where(...):exec()`"
                        .into(),
                ));
            }
            lua.create_userdata(DeleteBuilder {
                state: Arc::new(Mutex::new(DeleteState {
                    db: this.db.clone(),
                    table: this.name.clone(),
                    wheres: Vec::new(),
                    where_params: Vec::new(),
                })),
            })
        });
    }
}
