use super::*;

// ============================================================================
// Column definition builder (Kotlin Exposed style)
// ============================================================================

#[derive(Debug, Clone)]
pub(super) struct ColumnSpec {
    pub(super) sql_type: String,
    pub(super) primary_key: bool,
    pub(super) auto_increment: bool,
    pub(super) not_null: bool,
    pub(super) unique: bool,
    pub(super) default_sql: Option<String>,
    pub(super) references: Option<(String, String)>,
    /// `CASCADE`, `SET NULL` or `RESTRICT`: what deleting the referenced row does to this one.
    pub(super) on_delete: Option<String>,
}

impl ColumnSpec {
    pub(super) fn new(sql_type: &str) -> Self {
        Self {
            sql_type: sql_type.to_string(),
            primary_key: false,
            auto_increment: false,
            not_null: false,
            unique: false,
            default_sql: None,
            references: None,
            on_delete: None,
        }
    }

    pub(super) fn to_ddl_for(&self, name: &str, dialect: DbDialect) -> String {
        let mut parts = vec![name.to_string()];

        match dialect {
            DbDialect::Sqlite => {
                parts.push(self.sql_type.clone());
                if self.primary_key {
                    parts.push("PRIMARY KEY".to_string());
                }
                if self.auto_increment {
                    parts.push("AUTOINCREMENT".to_string());
                }
            }
            DbDialect::Postgres => {
                if self.primary_key && self.auto_increment {
                    parts.push("BIGSERIAL PRIMARY KEY".to_string());
                } else {
                    let pg_type = match self.sql_type.as_str() {
                        "REAL" => "DOUBLE PRECISION",
                        "BLOB" => "BYTEA",
                        other => other,
                    };
                    parts.push(pg_type.to_string());
                    if self.primary_key {
                        parts.push("PRIMARY KEY".to_string());
                    }
                }
            }
            DbDialect::Mysql => {
                let my_type = match self.sql_type.as_str() {
                    "INTEGER" => "BIGINT",
                    "TEXT" if self.unique || self.primary_key => "VARCHAR(255)",
                    "REAL" => "DOUBLE",
                    other => other,
                };
                parts.push(my_type.to_string());
                if self.primary_key {
                    parts.push("PRIMARY KEY".to_string());
                }
                if self.auto_increment {
                    parts.push("AUTO_INCREMENT".to_string());
                }
            }
        }

        if self.not_null {
            parts.push("NOT NULL".to_string());
        }
        if self.unique {
            parts.push("UNIQUE".to_string());
        }
        if let Some(ref def) = self.default_sql {
            // `default_now()` on a datetime column (stored as TEXT). MySQL accepts an expression
            // default on TEXT only in parentheses, and `UTC_TIMESTAMP()` matches SQLite's UTC
            // `datetime('now')`.
            // Under MySQL's default `NO_BACKSLASH_ESCAPES=OFF`, a string literal containing `\`
            // must also double backslashes so `DEFAULT 'x\'` cannot break out of the literal.
            let owned_mysql: String;
            let norm_def = match (dialect, def.as_str()) {
                (DbDialect::Postgres, "(datetime('now'))") => "CURRENT_TIMESTAMP",
                (DbDialect::Mysql, "(datetime('now'))") => "(UTC_TIMESTAMP())",
                (DbDialect::Mysql, s) if s.starts_with('\'') && s.ends_with('\'') => {
                    owned_mysql = s.replace('\\', "\\\\");
                    owned_mysql.as_str()
                }
                _ => def.as_str(),
            };
            parts.push(format!("DEFAULT {norm_def}"));
        }
        if let Some((ref r_tbl, ref r_col)) = self.references {
            parts.push(format!("REFERENCES {r_tbl}({r_col})"));
            if let Some(action) = &self.on_delete {
                parts.push(format!("ON DELETE {action}"));
            }
        }
        parts.join(" ")
    }
}

#[derive(Clone)]
pub(super) struct ColumnBuilder {
    pub(super) spec: Arc<Mutex<ColumnSpec>>,
}

impl ColumnBuilder {
    pub(super) fn new(sql_type: &str) -> Self {
        Self {
            spec: Arc::new(Mutex::new(ColumnSpec::new(sql_type))),
        }
    }

    pub(super) fn snapshot(&self) -> ColumnSpec {
        self.spec.lock().unwrap().clone()
    }
}

impl UserData for ColumnBuilder {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_function("primary_key", |_, ud: AnyUserData| {
            ud.borrow::<ColumnBuilder>()?
                .spec
                .lock()
                .unwrap()
                .primary_key = true;
            Ok(ud)
        });
        methods.add_function("auto_increment", |_, ud: AnyUserData| {
            ud.borrow::<ColumnBuilder>()?
                .spec
                .lock()
                .unwrap()
                .auto_increment = true;
            Ok(ud)
        });
        methods.add_function("not_null", |_, ud: AnyUserData| {
            ud.borrow::<ColumnBuilder>()?.spec.lock().unwrap().not_null = true;
            Ok(ud)
        });
        methods.add_function("unique", |_, ud: AnyUserData| {
            ud.borrow::<ColumnBuilder>()?.spec.lock().unwrap().unique = true;
            Ok(ud)
        });
        methods.add_function("default_now", |_, ud: AnyUserData| {
            ud.borrow::<ColumnBuilder>()?
                .spec
                .lock()
                .unwrap()
                .default_sql = Some("(datetime('now'))".to_string());
            Ok(ud)
        });
        methods.add_function("default", |_, (ud, val): (AnyUserData, Value)| {
            // A column default is embedded as a SQL literal, so only scalar
            // values are accepted. Any other type used to be rendered with
            // its Lua debug representation (`table: 0x7f...`), producing a
            // literal that is at best meaningless and at worst an injection
            // vector.
            let sql = match val {
                Value::Integer(n) => n.to_string(),
                Value::Number(f) => {
                    if !f.is_finite() {
                        return Err(mlua::Error::RuntimeError(
                            "ob:db default() does not accept NaN or Infinity".into(),
                        ));
                    }
                    f.to_string()
                }
                Value::Boolean(b) => if b { "1" } else { "0" }.to_string(),
                Value::String(s) => {
                    let escaped = s.to_str()?.replace('\'', "''");
                    format!("'{escaped}'")
                }
                Value::Nil => "NULL".to_string(),
                other => {
                    return Err(mlua::Error::RuntimeError(format!(
                        "ob:db default() accepts a string, number, boolean or nil (got {other:?})"
                    )));
                }
            };
            ud.borrow::<ColumnBuilder>()?
                .spec
                .lock()
                .unwrap()
                .default_sql = Some(sql);
            Ok(ud)
        });
        // `:on_delete("cascade" | "set_null" | "restrict")` after `:references(...)`.
        methods.add_function("on_delete", |_, (ud, action): (AnyUserData, String)| {
            let action = on_delete_sql(&action)?;
            ud.borrow::<ColumnBuilder>()?.spec.lock().unwrap().on_delete = Some(action.into());
            Ok(ud)
        });
        methods.add_function(
            "references",
            |_, (ud, table, col): (AnyUserData, String, String)| {
                validate_ident(&table)?;
                validate_ident(&col)?;
                ud.borrow::<ColumnBuilder>()?
                    .spec
                    .lock()
                    .unwrap()
                    .references = Some((table, col));
                Ok(ud)
            },
        );
    }
}

/// The SQL action for a `:on_delete(...)` name.
pub fn on_delete_sql(name: &str) -> mlua::Result<&'static str> {
    match name.to_ascii_lowercase().replace(' ', "_").as_str() {
        "cascade" => Ok("CASCADE"),
        "set_null" => Ok("SET NULL"),
        "restrict" => Ok("RESTRICT"),
        other => Err(mlua::Error::RuntimeError(format!(
            "on_delete: unknown action '{other}' (expected 'cascade', 'set_null' or 'restrict')"
        ))),
    }
}

/// A column of a generated table (used by `ob g model` to write the migration).
#[derive(Debug, Clone)]
pub struct ModelColumn {
    pub name: String,
    /// `INTEGER`, `TEXT`, `REAL` or `BLOB`, as the `db.*()` constructors produce.
    pub sql_type: &'static str,
    pub primary_key: bool,
    pub auto_increment: bool,
    pub not_null: bool,
    pub unique: bool,
    pub default_sql: Option<String>,
    /// `REFERENCES table(column)`.
    pub references: Option<(String, String)>,
    /// `CASCADE`, `SET NULL` or `RESTRICT` (see `on_delete_sql`).
    pub on_delete: Option<String>,
}

/// `CREATE TABLE IF NOT EXISTS` for `table`, exactly as `conn:create_tables()` would emit it for
/// `dialect`, so a migration and the model never disagree.
pub fn create_table_sql(table: &str, cols: &[ModelColumn], dialect: DbDialect) -> String {
    let defs: Vec<String> = cols
        .iter()
        .map(|c| {
            let mut spec = ColumnSpec::new(c.sql_type);
            spec.primary_key = c.primary_key;
            spec.auto_increment = c.auto_increment;
            spec.not_null = c.not_null;
            spec.unique = c.unique;
            spec.default_sql = c.default_sql.clone();
            spec.references = c.references.clone();
            spec.on_delete = c.on_delete.clone();
            spec.to_ddl_for(&c.name, dialect)
        })
        .collect();
    format!(
        "CREATE TABLE IF NOT EXISTS {table} (\n  {}\n)",
        defs.join(",\n  ")
    )
}
