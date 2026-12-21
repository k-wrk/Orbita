use super::*;

#[derive(Clone)]
pub(super) struct MongoDelete {
    pub(super) pool: MongoPool,
    pub(super) db: String,
    pub(super) coll: String,
    pub(super) filters: Vec<Document>,
}

#[derive(Clone)]
pub(super) struct DeleteBuilder {
    pub(super) state: Arc<Mutex<MongoDelete>>,
}

impl UserData for DeleteBuilder {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_function("where", |lua, (ud, filters): (AnyUserData, Table)| {
            let d = lua_filter_to_bson(lua, &filters)?;
            let db = ud.borrow::<DeleteBuilder>()?;
            validate_filter(&d, db.state.lock().unwrap().pool.allow_server_side_js)
                .map_err(mlua::Error::RuntimeError)?;
            db.state.lock().unwrap().filters.push(d);
            Ok(ud)
        });

        methods.add_async_method("exec", |_, this, ()| async move {
            let (pool, db, coll, filter) = {
                let st = this.state.lock().unwrap();
                (
                    st.pool.clone(),
                    st.db.clone(),
                    st.coll.clone(),
                    combine_filters(&st.filters),
                )
            };
            let n = pool
                .call_async(db, coll, Action::DeleteMany { filter })
                .await
                .map_err(mlua::Error::RuntimeError)?;
            Ok(bson_as_u64(&n))
        });
    }
}
