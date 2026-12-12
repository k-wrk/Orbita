use super::*;

pub(super) struct UpdateState {
    pub(super) db: OrbDb,
    pub(super) table: String,
    pub(super) sets: Vec<String>,
    pub(super) set_params: Vec<SqlValue>,
    pub(super) wheres: Vec<String>,
    pub(super) where_params: Vec<SqlValue>,
}

#[derive(Clone)]
pub(super) struct UpdateBuilder {
    pub(super) state: Arc<Mutex<UpdateState>>,
}

impl UserData for UpdateBuilder {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_function("where", |_, (ud, filters): (AnyUserData, Table)| {
            let (clause, params) = build_where_from_table(&filters)?;
            if !clause.is_empty() {
                let ub = ud.borrow::<UpdateBuilder>()?;
                let mut st = ub.state.lock().unwrap();
                st.wheres.push(clause);
                st.where_params.extend(params);
            }
            Ok(ud)
        });

        methods.add_method("exec", |_, this, ()| {
            let st = this.state.lock().unwrap();
            let mut sql = format!("UPDATE {} SET {}", st.table, st.sets.join(", "));
            if !st.wheres.is_empty() {
                sql.push_str(" WHERE ");
                sql.push_str(&st.wheres.join(" AND "));
            }
            let mut all_params = st.set_params.clone();
            all_params.extend(st.where_params.clone());
            st.db.exec_sql(&sql, &all_params)
        });
    }
}
