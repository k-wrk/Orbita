use super::*;

// ============================================================================
// Collection — raw operations + ActiveRecord-style ORM
// ============================================================================

#[derive(Clone)]
pub(super) struct MongoCollection {
    pub(super) pool: MongoPool,
    pub(super) db: String,
    pub(super) name: String,
}

impl MongoCollection {
    pub(super) fn query(&self) -> MongoQuery {
        MongoQuery::new(self.pool.clone(), self.db.clone(), self.name.clone())
    }

    /// Builds a filter document and validates it against the operator
    /// allowlist and the server-side JavaScript rules.
    pub(super) fn filter(&self, lua: &Lua, filter: Option<&Table>) -> LuaResult<Document> {
        let doc = match filter {
            Some(t) => lua_filter_to_bson(lua, t)?,
            None => Document::new(),
        };
        validate_filter(&doc, self.pool.allow_server_side_js).map_err(mlua::Error::RuntimeError)?;
        Ok(doc)
    }

    /// Validates a raw update document against the update-operator allowlist.
    pub(super) fn update_doc(&self, lua: &Lua, update: &Table) -> LuaResult<Document> {
        let doc = lua_table_to_document(lua, update)?;
        validate_update(&doc, self.pool.allow_server_side_js).map_err(mlua::Error::RuntimeError)?;
        Ok(doc)
    }
}

impl UserData for MongoCollection {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        // ---------------------------------------------------------------
        // Raw collection API
        // ---------------------------------------------------------------

        // coll:insert_one(doc) -> id
        methods.add_method("insert_one", |lua, this, doc: Table| {
            let d = lua_table_to_document(lua, &doc)?;
            let res = this
                .pool
                .call(&this.db, &this.name, Action::InsertOne { doc: d })
                .map_err(mlua::Error::RuntimeError)?;
            let id = bson_as_document(&res)
                .and_then(|doc| doc.get("_id").map(bson_id_to_string))
                .unwrap_or_default();
            Ok(Value::String(lua.create_string(&id)?))
        });

        // coll:insert_many(docs) -> count
        methods.add_method("insert_many", |lua, this, docs: Table| {
            let len = docs.raw_len();
            let mut list = Vec::with_capacity(len);
            for i in 1..=len {
                let t: Table = docs.raw_get(i)?;
                list.push(lua_table_to_document(lua, &t)?);
            }
            let res = this
                .pool
                .call(&this.db, &this.name, Action::InsertMany { docs: list })
                .map_err(mlua::Error::RuntimeError)?;
            Ok(bson_array_values(&res).len())
        });

        // coll:find_all(filter?) -> rows
        methods.add_method("find_all", |lua, this, filter: Option<Table>| {
            let f = this.filter(lua, filter.as_ref())?;
            let res = this
                .pool
                .call(
                    &this.db,
                    &this.name,
                    Action::Find {
                        filter: f,
                        sort: None,
                        projection: None,
                        limit: Some(this.pool.default_limit),
                        skip: None,
                    },
                )
                .map_err(mlua::Error::RuntimeError)?;
            bson_docs_to_lua(lua, &bson_array_docs(&res))
        });

        // coll:find_one(filter?) -> row | nil
        methods.add_method("find_one", |lua, this, filter: Option<Table>| {
            let f = this.filter(lua, filter.as_ref())?;
            validate_filter(&f, this.pool.allow_server_side_js)
                .map_err(mlua::Error::RuntimeError)?;
            let res = this
                .pool
                .call(&this.db, &this.name, Action::FindOne { filter: f })
                .map_err(mlua::Error::RuntimeError)?;
            match bson_as_document(&res) {
                Some(doc) => Ok(Value::Table(bson_to_lua(lua, &doc)?)),
                None => Ok(Value::Nil),
            }
        });

        // coll:update_one(filter, update) -> modified_count
        methods.add_method(
            "update_one",
            |lua, this, (filter, update): (Table, Table)| {
                let f = this.filter(lua, Some(&filter))?;
                let u = this.update_doc(lua, &update)?;
                let res = this
                    .pool
                    .call(
                        &this.db,
                        &this.name,
                        Action::UpdateMany {
                            filter: f,
                            update: u,
                        },
                    )
                    .map_err(mlua::Error::RuntimeError)?;
                Ok(bson_as_u64(&res))
            },
        );

        // coll:delete_one(filter) -> deleted_count
        methods.add_method("delete_one", |lua, this, filter: Table| {
            let f = this.filter(lua, Some(&filter))?;
            validate_filter(&f, this.pool.allow_server_side_js)
                .map_err(mlua::Error::RuntimeError)?;
            let res = this
                .pool
                .call(&this.db, &this.name, Action::DeleteMany { filter: f })
                .map_err(mlua::Error::RuntimeError)?;
            Ok(bson_as_u64(&res))
        });

        // coll:delete_many(filter?) -> deleted_count
        methods.add_method("delete_many", |lua, this, filter: Option<Table>| {
            let f = this.filter(lua, filter.as_ref())?;
            let res = this
                .pool
                .call(&this.db, &this.name, Action::DeleteMany { filter: f })
                .map_err(mlua::Error::RuntimeError)?;
            Ok(bson_as_u64(&res))
        });

        // coll:distinct(field) -> values
        methods.add_method("distinct", |lua, this, field: String| {
            validate_field(&field)?;
            let res = this
                .pool
                .call(&this.db, &this.name, Action::Distinct { field })
                .map_err(mlua::Error::RuntimeError)?;
            let out = lua.create_table()?;
            for (i, v) in bson_array_values(&res).iter().enumerate() {
                out.set(i + 1, bson_to_lua_value(lua, v)?)?;
            }
            Ok(out)
        });

        // coll:aggregate(pipeline) -> rows
        methods.add_method("aggregate", |lua, this, pipeline: Table| {
            let len = pipeline.raw_len();
            let mut stages = Vec::with_capacity(len);
            for i in 1..=len {
                let t: Table = pipeline.raw_get(i)?;
                stages.push(lua_table_to_document(lua, &t)?);
            }
            validate_pipeline(&stages, this.pool.allow_server_side_js)
                .map_err(mlua::Error::RuntimeError)?;
            // The cap is applied as a trailing $limit stage so the pipeline
            // semantics are preserved.
            let mut stages = stages;
            if this.pool.default_limit > 0 {
                let mut limit_stage = Document::new();
                limit_stage.insert("$limit", Bson::Int64(this.pool.default_limit as i64));
                stages.push(limit_stage);
            }
            let res = this
                .pool
                .call(&this.db, &this.name, Action::Aggregate { pipeline: stages })
                .map_err(mlua::Error::RuntimeError)?;
            bson_docs_to_lua(lua, &bson_array_docs(&res))
        });

        // coll:create_index(keys, opts?) -> index name
        methods.add_method(
            "create_index",
            |lua, this, (keys, opts): (Table, Option<Table>)| {
                let k = lua_table_to_document(lua, &keys)?;
                let unique = match &opts {
                    Some(o) => o.get::<bool>("unique").unwrap_or(false),
                    None => false,
                };
                let res = this
                    .pool
                    .call(
                        &this.db,
                        &this.name,
                        Action::CreateIndex { keys: k, unique },
                    )
                    .map_err(mlua::Error::RuntimeError)?;
                Ok(Value::String(lua.create_string(bson_as_string(&res))?))
            },
        );

        // coll:list_indexes() -> rows
        methods.add_method("list_indexes", |lua, this, ()| {
            let res = this
                .pool
                .call(&this.db, &this.name, Action::ListIndexes)
                .map_err(mlua::Error::RuntimeError)?;
            bson_docs_to_lua(lua, &bson_array_docs(&res))
        });

        // coll:drop() -> bool
        methods.add_method("drop", |_, this, ()| {
            let res = this
                .pool
                .call(&this.db, &this.name, Action::Drop)
                .map_err(mlua::Error::RuntimeError)?;
            Ok(matches!(res, Bson::Boolean(true)))
        });

        // coll:name() -> string
        methods.add_method("name", |_, this, ()| Ok(this.name.clone()));

        // ---------------------------------------------------------------
        // ORM (ActiveRecord-style), mirroring `ob:db`
        // ---------------------------------------------------------------

        // coll:insert(row) -> id
        methods.add_method("insert", |lua, this, row: Table| {
            let d = lua_table_to_document(lua, &row)?;
            let res = this
                .pool
                .call(&this.db, &this.name, Action::InsertOne { doc: d })
                .map_err(mlua::Error::RuntimeError)?;
            let id = bson_as_document(&res)
                .and_then(|doc| doc.get("_id").map(bson_id_to_string))
                .unwrap_or_default();
            Ok(Value::String(lua.create_string(&id)?))
        });

        // coll:create(row) -> row (with the generated _id)
        methods.add_method("create", |lua, this, row: Table| {
            let d = lua_table_to_document(lua, &row)?;
            let res = this
                .pool
                .call(&this.db, &this.name, Action::InsertOne { doc: d })
                .map_err(mlua::Error::RuntimeError)?;
            let id = bson_as_document(&res)
                .and_then(|doc| doc.get("_id").map(bson_id_to_string))
                .unwrap_or_default();
            let out = lua.create_table()?;
            for pair in row.pairs::<String, Value>() {
                let (k, v) = pair?;
                out.set(k, v)?;
            }
            out.set("_id", lua.create_string(&id)?)?;
            Ok(Value::Table(out))
        });

        // coll:find(id) -> row | nil
        //
        // Only an id is accepted here. For a filter use `find_one(filters)`
        // (single document) or `find_all(filters)` (list).
        methods.add_method("find", |lua, this, id: Value| {
            if matches!(id, Value::Table(_)) {
                return Err(mlua::Error::RuntimeError(
                    "ob:mongo find() expects an id. Use find_one(filters) for a single document or find_all(filters) for a list."
                        .into(),
                ));
            }
            let f = id_filter(&id)?;
            let res = this
                .pool
                .call(&this.db, &this.name, Action::FindOne { filter: f })
                .map_err(mlua::Error::RuntimeError)?;
            match bson_as_document(&res) {
                Some(doc) => Ok(Value::Table(bson_to_lua(lua, &doc)?)),
                None => Ok(Value::Nil),
            }
        });

        // coll:find_by(filters) -> row | nil
        methods.add_method("find_by", |lua, this, filters: Table| {
            let f = lua_filter_to_bson(lua, &filters)?;
            let res = this
                .pool
                .call(&this.db, &this.name, Action::FindOne { filter: f })
                .map_err(mlua::Error::RuntimeError)?;
            match bson_as_document(&res) {
                Some(doc) => Ok(Value::Table(bson_to_lua(lua, &doc)?)),
                None => Ok(Value::Nil),
            }
        });

        // coll:all() -> rows
        methods.add_method("all", |lua, this, ()| {
            let res = this
                .pool
                .call(
                    &this.db,
                    &this.name,
                    Action::Find {
                        filter: Document::new(),
                        sort: None,
                        projection: None,
                        limit: Some(this.pool.default_limit),
                        skip: None,
                    },
                )
                .map_err(mlua::Error::RuntimeError)?;
            bson_docs_to_lua(lua, &bson_array_docs(&res))
        });

        // coll:count(filters?) -> n
        methods.add_method("count", |lua, this, filters: Option<Table>| {
            let f = this.filter(lua, filters.as_ref())?;
            let res = this
                .pool
                .call(&this.db, &this.name, Action::Count { filter: f })
                .map_err(mlua::Error::RuntimeError)?;
            Ok(bson_as_u64(&res))
        });

        // coll:exists(filters?) -> bool
        methods.add_method("exists", |lua, this, filters: Option<Table>| {
            let f = this.filter(lua, filters.as_ref())?;
            let res = this
                .pool
                .call(&this.db, &this.name, Action::Count { filter: f })
                .map_err(mlua::Error::RuntimeError)?;
            Ok(bson_as_u64(&res) > 0)
        });

        // coll:destroy(id) -> bool
        methods.add_method("destroy", |_, this, id: Value| {
            let f = id_filter(&id)?;
            validate_filter(&f, this.pool.allow_server_side_js)
                .map_err(mlua::Error::RuntimeError)?;
            let res = this
                .pool
                .call(&this.db, &this.name, Action::DeleteMany { filter: f })
                .map_err(mlua::Error::RuntimeError)?;
            Ok(bson_as_u64(&res) > 0)
        });

        // coll:toggle(id, "col") -> boolean — flips a boolean-ish field.
        methods.add_method("toggle", |_, this, (id, col): (Value, String)| {
            validate_field(&col)?;
            let f = id_filter(&id)?;
            let current = this
                .pool
                .call(&this.db, &this.name, Action::FindOne { filter: f.clone() })
                .map_err(mlua::Error::RuntimeError)?;

            let Some(doc) = bson_as_document(&current) else {
                return Ok(false);
            };

            let flipped = match doc.get(col.as_str()) {
                Some(Bson::Boolean(b)) => Bson::Boolean(!*b),
                Some(Bson::Int32(i)) => Bson::Int32(if *i != 0 { 0 } else { 1 }),
                Some(Bson::Int64(i)) => Bson::Int64(if *i != 0 { 0 } else { 1 }),
                Some(Bson::Double(d)) => Bson::Double(if *d != 0.0 { 0.0 } else { 1.0 }),
                _ => Bson::Boolean(true),
            };

            let mut set = Document::new();
            set.insert(col.clone(), flipped);
            let mut update = Document::new();
            update.insert("$set", Bson::Document(set));

            let res = this
                .pool
                .call(
                    &this.db,
                    &this.name,
                    Action::UpdateMany { filter: f, update },
                )
                .map_err(mlua::Error::RuntimeError)?;
            Ok(bson_as_u64(&res) > 0)
        });

        // coll:where(filters) -> QueryBuilder
        // coll:where(column, op, value) -> QueryBuilder
        methods.add_method(
            "where",
            |lua, this, (first, op, val): (Value, Option<String>, Option<Value>)| {
                let mut q = this.query();
                match first {
                    Value::Table(tbl) => {
                        let d = this.filter(lua, Some(&tbl))?;
                        q.push_filter(d);
                    }
                    Value::String(col_s) => {
                        let col = col_s.to_str()?.to_string();
                        validate_field(&col)?;
                        let operator = op.unwrap_or_else(|| "=".to_string());
                        let v = val.unwrap_or(Value::Nil);
                        let d = build_comparison(lua, &col, &operator, v)?;
                        q.push_filter(d);
                    }
                    _ => {
                        return Err(mlua::Error::RuntimeError(
                            "where() expects a table or (column, op, value)".into(),
                        ));
                    }
                }
                lua.create_userdata(QueryBuilder {
                    state: Arc::new(Mutex::new(q)),
                })
            },
        );

        // coll:where_like(column, pattern) -> QueryBuilder
        methods.add_method(
            "where_like",
            |lua, this, (col, pattern): (String, String)| {
                validate_field(&col)?;
                let mut ops = Document::new();
                ops.insert("$regex", regex_value(&like_to_regex(&pattern), ""));
                let mut d = Document::new();
                d.insert(col, Bson::Document(ops));
                let mut q = this.query();
                q.push_filter(d);
                lua.create_userdata(QueryBuilder {
                    state: Arc::new(Mutex::new(q)),
                })
            },
        );

        // coll:where_regex(column, pattern, options?) -> QueryBuilder
        methods.add_method(
            "where_regex",
            |lua, this, (col, pattern, opts): (String, String, Option<String>)| {
                validate_field(&col)?;
                let mut ops = Document::new();
                ops.insert(
                    "$regex",
                    regex_value(&pattern, opts.as_deref().unwrap_or("")),
                );
                let mut d = Document::new();
                d.insert(col, Bson::Document(ops));
                let mut q = this.query();
                q.push_filter(d);
                lua.create_userdata(QueryBuilder {
                    state: Arc::new(Mutex::new(q)),
                })
            },
        );

        // coll:where_or_like({ columns }, pattern) -> QueryBuilder
        methods.add_method(
            "where_or_like",
            |lua, this, (cols, pattern): (Table, String)| {
                let len = cols.raw_len();
                let mut branches = Vec::with_capacity(len);
                for i in 1..=len {
                    let c: String = cols.raw_get(i)?;
                    validate_field(&c)?;
                    let mut ops = Document::new();
                    ops.insert("$regex", regex_value(&like_to_regex(&pattern), ""));
                    let mut d = Document::new();
                    d.insert(c, Bson::Document(ops));
                    branches.push(Bson::Document(d));
                }
                let mut q = this.query();
                if !branches.is_empty() {
                    let mut d = Document::new();
                    d.insert("$or", Bson::Array(branches));
                    q.push_filter(d);
                }
                lua.create_userdata(QueryBuilder {
                    state: Arc::new(Mutex::new(q)),
                })
            },
        );

        // coll:select(cols?) -> QueryBuilder
        methods.add_method("select", |lua, this, cols: Option<Table>| {
            let mut q = this.query();
            if let Some(t) = cols {
                let len = t.raw_len();
                for i in 1..=len {
                    let c: String = t.raw_get(i)?;
                    validate_field(&c)?;
                    let mut projection = q.projection.clone().unwrap_or_default();
                    projection.insert(c, Bson::Int32(1));
                    q.projection = Some(projection);
                }
            }
            lua.create_userdata(QueryBuilder {
                state: Arc::new(Mutex::new(q)),
            })
        });

        // coll:update(id, values) -> bool  |  coll:update(values) -> UpdateBuilder
        methods.add_method(
            "update",
            |lua, this, (first, second): (Value, Option<Table>)| {
                if let Some(values) = second {
                    // coll:update(id, { ... })
                    let mut sets = Document::new();
                    for pair in values.pairs::<String, Value>() {
                        let (k, v) = pair?;
                        validate_field(&k)?;
                        let bson = lua_to_bson(lua, &v)?;
                        sets.insert(k, bson);
                    }
                    if sets.is_empty() {
                        return Err(mlua::Error::RuntimeError(
                            "ob:mongo update requires at least one field".into(),
                        ));
                    }
                    let mut update = Document::new();
                    update.insert("$set", Bson::Document(sets));
                    let f = id_filter(&first)?;
                    let res = this
                        .pool
                        .call(
                            &this.db,
                            &this.name,
                            Action::UpdateMany { filter: f, update },
                        )
                        .map_err(mlua::Error::RuntimeError)?;
                    return Ok(Value::Boolean(bson_as_u64(&res) > 0));
                }

                // coll:update({ ... }) -> UpdateBuilder
                let Value::Table(values) = first else {
                    return Err(mlua::Error::RuntimeError(
                        "ob:mongo update expects (table) or (id, table)".into(),
                    ));
                };
                let mut sets = Document::new();
                for pair in values.pairs::<String, Value>() {
                    let (k, v) = pair?;
                    validate_field(&k)?;
                    let bson = lua_to_bson(lua, &v)?;
                    sets.insert(k, bson);
                }
                if sets.is_empty() {
                    return Err(mlua::Error::RuntimeError(
                        "ob:mongo update requires at least one field".into(),
                    ));
                }
                let ud = lua.create_userdata(UpdateBuilder {
                    state: Arc::new(Mutex::new(MongoUpdate {
                        pool: this.pool.clone(),
                        db: this.db.clone(),
                        coll: this.name.clone(),
                        sets,
                        filters: Vec::new(),
                    })),
                })?;
                Ok(Value::UserData(ud))
            },
        );

        // coll:delete() -> DeleteBuilder
        methods.add_method("delete", |lua, this, ()| {
            lua.create_userdata(DeleteBuilder {
                state: Arc::new(Mutex::new(MongoDelete {
                    pool: this.pool.clone(),
                    db: this.db.clone(),
                    coll: this.name.clone(),
                    filters: Vec::new(),
                })),
            })
        });
    }
}
