use super::*;

// ============================================================================
// Update / delete builders (ORM)
// ============================================================================

#[derive(Clone)]
pub(super) struct MongoUpdate {
    pub(super) pool: MongoPool,
    pub(super) db: String,
    pub(super) coll: String,
    pub(super) sets: Document,
    pub(super) filters: Vec<Document>,
}

#[derive(Clone)]
pub(super) struct UpdateBuilder {
    pub(super) state: Arc<Mutex<MongoUpdate>>,
}

impl UserData for UpdateBuilder {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_function("where", |lua, (ud, filters): (AnyUserData, Table)| {
            let d = lua_filter_to_bson(lua, &filters)?;
            let ub = ud.borrow::<UpdateBuilder>()?;
            validate_filter(&d, ub.state.lock().unwrap().pool.allow_server_side_js)
                .map_err(mlua::Error::RuntimeError)?;
            ub.state.lock().unwrap().filters.push(d);
            Ok(ud)
        });

        methods.add_async_method("exec", |_, this, ()| async move {
            let (pool, db, coll, filter, update) = {
                let st = this.state.lock().unwrap();
                let mut update = Document::new();
                update.insert("$set", Bson::Document(st.sets.clone()));
                (
                    st.pool.clone(),
                    st.db.clone(),
                    st.coll.clone(),
                    combine_filters(&st.filters),
                    update,
                )
            };
            let n = pool
                .call_async(db, coll, Action::UpdateMany { filter, update })
                .await
                .map_err(mlua::Error::RuntimeError)?;
            Ok(bson_as_u64(&n))
        });
    }
}
