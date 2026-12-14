use super::*;

// ============================================================================
// Fluent QueryBuilder / UpdateBuilder / DeleteBuilder
// ============================================================================

pub(super) struct QueryState {
    pub(super) db: OrbDb,
    pub(super) table: String,
    pub(super) columns: Vec<String>,
    pub(super) joins: Vec<String>,
    pub(super) wheres: Vec<String>,
    pub(super) params: Vec<SqlValue>,
    pub(super) order_by: Vec<String>,
    pub(super) limit: Option<usize>,
    pub(super) offset: Option<usize>,
}

#[derive(Clone)]
pub(super) struct QueryBuilder {
    pub(super) state: Arc<Mutex<QueryState>>,
}

impl QueryBuilder {
    pub(super) fn build_select_sql(&self, force_limit: Option<usize>) -> (String, Vec<SqlValue>) {
        let st = self.state.lock().unwrap();
        let cols = if st.columns.is_empty() {
            "*".to_string()
        } else {
            st.columns.join(", ")
        };
        let mut sql = format!("SELECT {cols} FROM {}", st.table);
        for j in &st.joins {
            sql.push(' ');
            sql.push_str(j);
        }
        if !st.wheres.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&st.wheres.join(" AND "));
        }
        if !st.order_by.is_empty() {
            sql.push_str(" ORDER BY ");
            sql.push_str(&st.order_by.join(", "));
        }
        if let Some(lim) = force_limit.or(st.limit) {
            sql.push_str(&format!(" LIMIT {lim}"));
        }
        if let Some(off) = st.offset {
            sql.push_str(&format!(" OFFSET {off}"));
        }
        (sql, st.params.clone())
    }
}

impl UserData for QueryBuilder {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        // :join("users", "tasks.user_id", "users.id")
        methods.add_function(
            "join",
            |_, (ud, table, left_col, right_col): (AnyUserData, String, String, String)| {
                validate_ident(&table)?;
                validate_col_ref(&left_col)?;
                validate_col_ref(&right_col)?;
                {
                    let qb = ud.borrow::<QueryBuilder>()?;
                    qb.state
                        .lock()
                        .unwrap()
                        .joins
                        .push(format!("INNER JOIN {table} ON {left_col} = {right_col}"));
                }
                Ok(ud)
            },
        );

        // :left_join("users", "tasks.user_id", "users.id")
        methods.add_function(
            "left_join",
            |_, (ud, table, left_col, right_col): (AnyUserData, String, String, String)| {
                validate_ident(&table)?;
                validate_col_ref(&left_col)?;
                validate_col_ref(&right_col)?;
                {
                    let qb = ud.borrow::<QueryBuilder>()?;
                    qb.state
                        .lock()
                        .unwrap()
                        .joins
                        .push(format!("LEFT JOIN {table} ON {left_col} = {right_col}"));
                }
                Ok(ud)
            },
        );

        // :where({ done = 0 }) ou :where("id", ">", 5)
        methods.add_function(
            "where",
            |_, (ud, first, op, val): (AnyUserData, Value, Option<String>, Option<Value>)| {
                let qb = ud.borrow::<QueryBuilder>()?;
                let mut st = qb.state.lock().unwrap();
                match first {
                    Value::Table(tbl) => {
                        for pair in tbl.pairs::<String, Value>() {
                            let (k, v) = pair?;
                            validate_col_ref(&k)?;
                            if matches!(v, Value::Nil) {
                                st.wheres.push(format!("{k} IS NULL"));
                            } else {
                                st.wheres.push(format!("{k} = ?"));
                                st.params.push(lua_val_to_sql(v)?);
                            }
                        }
                    }
                    Value::String(col_s) => {
                        let col = col_s.to_str()?.to_string();
                        validate_col_ref(&col)?;
                        let operator = op.unwrap_or_else(|| "=".to_string());
                        validate_op(&operator)?;
                        let v = val.unwrap_or(Value::Nil);
                        st.wheres.push(format!("{col} {operator} ?"));
                        st.params.push(lua_val_to_sql(v)?);
                    }
                    _ => {
                        return Err(mlua::Error::RuntimeError(
                            "where() expects a table or (column, op, value)".into(),
                        ));
                    }
                }
                drop(st);
                drop(qb);
                Ok(ud)
            },
        );

        // :where_like("title", "%orb%")
        methods.add_function(
            "where_like",
            |_, (ud, col, pattern): (AnyUserData, String, String)| {
                validate_col_ref(&col)?;
                {
                    let qb = ud.borrow::<QueryBuilder>()?;
                    let mut st = qb.state.lock().unwrap();
                    st.wheres.push(format!("{col} LIKE ?"));
                    st.params.push(SqlValue::Text(pattern));
                }
                Ok(ud)
            },
        );

        // :where_in("project_id", { 1, 2, 3 }); an empty list matches nothing
        methods.add_function(
            "where_in",
            |_, (ud, col, values): (AnyUserData, String, Table)| {
                validate_col_ref(&col)?;
                let mut params = Vec::new();
                for i in 1..=values.raw_len() {
                    params.push(lua_val_to_sql(values.raw_get(i)?)?);
                }
                {
                    let qb = ud.borrow::<QueryBuilder>()?;
                    let mut st = qb.state.lock().unwrap();
                    if params.is_empty() {
                        st.wheres.push("1 = 0".to_string());
                    } else {
                        let marks = vec!["?"; params.len()].join(", ");
                        st.wheres.push(format!("{col} IN ({marks})"));
                        st.params.extend(params);
                    }
                }
                Ok(ud)
            },
        );

        // :where_or_like({ "title", "description" }, "%orb%")
        methods.add_function(
            "where_or_like",
            |_, (ud, cols, pattern): (AnyUserData, Table, String)| {
                let mut clauses = Vec::new();
                let mut new_params = Vec::new();
                let len = cols.raw_len();
                for i in 1..=len {
                    let c: String = cols.raw_get(i)?;
                    validate_col_ref(&c)?;
                    clauses.push(format!("{c} LIKE ?"));
                    new_params.push(SqlValue::Text(pattern.clone()));
                }
                if !clauses.is_empty() {
                    let qb = ud.borrow::<QueryBuilder>()?;
                    let mut st = qb.state.lock().unwrap();
                    st.wheres.push(format!("({})", clauses.join(" OR ")));
                    st.params.extend(new_params);
                }
                Ok(ud)
            },
        );

        // :order_by("id", "desc")
        methods.add_function(
            "order_by",
            |_, (ud, col, dir): (AnyUserData, String, Option<String>)| {
                validate_col_ref(&col)?;
                let d = dir
                    .unwrap_or_else(|| "asc".to_string())
                    .to_ascii_uppercase();
                if d != "ASC" && d != "DESC" {
                    return Err(mlua::Error::RuntimeError(format!(
                        "order_by direction must be 'asc' or 'desc', got '{d}'"
                    )));
                }
                {
                    let qb = ud.borrow::<QueryBuilder>()?;
                    qb.state.lock().unwrap().order_by.push(format!("{col} {d}"));
                }
                Ok(ud)
            },
        );

        methods.add_function("limit", |_, (ud, n): (AnyUserData, usize)| {
            ud.borrow::<QueryBuilder>()?.state.lock().unwrap().limit = Some(n);
            Ok(ud)
        });

        methods.add_function("offset", |_, (ud, n): (AnyUserData, usize)| {
            ud.borrow::<QueryBuilder>()?.state.lock().unwrap().offset = Some(n);
            Ok(ud)
        });

        methods.add_method("all", |lua, this, ()| {
            let (sql, params) = this.build_select_sql(None);
            let db = this.state.lock().unwrap().db.clone();
            db.query_rows(lua, &sql, &params)
        });

        methods.add_method("first", |lua, this, ()| {
            let (sql, params) = this.build_select_sql(Some(1));
            let db = this.state.lock().unwrap().db.clone();
            let rows = db.query_rows(lua, &sql, &params)?;
            if rows.raw_len() == 0 {
                Ok(Value::Nil)
            } else {
                rows.raw_get::<Value>(1)
            }
        });

        methods.add_method("count", |lua, this, ()| {
            let (sql, params, db) = {
                let st = this.state.lock().unwrap();
                let mut s = format!("SELECT COUNT(*) as total FROM {}", st.table);
                if !st.wheres.is_empty() {
                    s.push_str(" WHERE ");
                    s.push_str(&st.wheres.join(" AND "));
                }
                (s, st.params.clone(), st.db.clone())
            };
            let rows = db.query_rows(lua, &sql, &params)?;
            if rows.raw_len() == 0 {
                return Ok(0i64);
            }
            let first: Table = rows.raw_get(1)?;
            Ok(first.get::<i64>("total").unwrap_or(0))
        });
    }
}
