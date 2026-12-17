use super::*;
use mlua::MetaMethod;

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
}

impl UserData for OrbTable {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        orm_async::table_methods(methods);
        methods.add_meta_function(
            MetaMethod::Index,
            |lua, (this, key): (AnyUserData, String)| orm_async::table_index(lua, &this, &key),
        );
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
