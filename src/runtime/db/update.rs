use super::*;
use mlua::MetaMethod;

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
        orm_async::update_methods(methods);
        methods.add_meta_function(
            MetaMethod::Index,
            |lua, (this, key): (AnyUserData, String)| orm_async::update_index(lua, &this, &key),
        );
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
    }
}
