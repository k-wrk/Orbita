use super::*;

pub(super) struct DeleteState {
    pub(super) db: OrbDb,
    pub(super) table: String,
    pub(super) wheres: Vec<String>,
    pub(super) where_params: Vec<SqlValue>,
}

#[derive(Clone)]
pub(super) struct DeleteBuilder {
    pub(super) state: Arc<Mutex<DeleteState>>,
}

impl UserData for DeleteBuilder {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_function("where", |_, (ud, filters): (AnyUserData, Table)| {
            let (clause, params) = build_where_from_table(&filters)?;
            if !clause.is_empty() {
                let db_b = ud.borrow::<DeleteBuilder>()?;
                let mut st = db_b.state.lock().unwrap();
                st.wheres.push(clause);
                st.where_params.extend(params);
            }
            Ok(ud)
        });

        methods.add_method("exec", |_, this, ()| {
            let st = this.state.lock().unwrap();
            let mut sql = format!("DELETE FROM {}", st.table);
            if !st.wheres.is_empty() {
                sql.push_str(" WHERE ");
                sql.push_str(&st.wheres.join(" AND "));
            }
            st.db.exec_sql(&sql, &st.where_params)
        });
    }
}
