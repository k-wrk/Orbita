use super::*;
use mlua::MetaMethod;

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
        orm_async::delete_methods(methods);
        methods.add_meta_function(
            MetaMethod::Index,
            |lua, (this, key): (AnyUserData, String)| orm_async::delete_index(lua, &this, &key),
        );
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
    }
}
