use super::*;

// ============================================================================
// Database & client
// ============================================================================

#[derive(Clone)]
pub(super) struct MongoDatabase {
    pub(super) pool: MongoPool,
    pub(super) name: String,
}

impl UserData for MongoDatabase {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        // db:collection(name) -> collection
        methods.add_method("collection", |lua, this, name: String| {
            lua.create_userdata(MongoCollection {
                pool: this.pool.clone(),
                db: this.name.clone(),
                name,
            })
        });

        // db:ping() -> bool
        methods.add_async_method("ping", |_, this, ()| async move {
            let res = this
                .pool
                .call_async(this.name.clone(), String::new(), Action::Ping)
                .await
                .map_err(mlua::Error::RuntimeError)?;
            Ok(matches!(res, Bson::Boolean(true)))
        });

        // db:name() -> string
        methods.add_method("name", |_, this, ()| Ok(this.name.clone()));
    }
}

#[derive(Clone)]
pub(super) struct MongoClient {
    pub(super) pool: MongoPool,
    pub(super) database: String,
}

impl UserData for MongoClient {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        // client:database(name?) -> database
        methods.add_method("database", |lua, this, name: Option<String>| {
            let db_name = name.unwrap_or_else(|| this.database.clone());
            lua.create_userdata(MongoDatabase {
                pool: this.pool.clone(),
                name: db_name,
            })
        });

        // client:database_name() -> string
        methods.add_method("database_name", |_, this, ()| Ok(this.database.clone()));
    }
}
