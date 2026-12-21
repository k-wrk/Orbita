use super::*;

// ============================================================================
// Query builder (ORM)
// ============================================================================

#[derive(Clone)]
pub(super) struct MongoQuery {
    pub(super) pool: MongoPool,
    pub(super) db: String,
    pub(super) coll: String,
    pub(super) filters: Vec<Document>,
    pub(super) sort: Document,
    pub(super) projection: Option<Document>,
    pub(super) limit: Option<u64>,
    pub(super) skip: Option<u64>,
}

impl MongoQuery {
    pub(super) fn new(pool: MongoPool, db: String, coll: String) -> Self {
        Self {
            pool,
            db,
            coll,
            filters: Vec::new(),
            sort: Document::new(),
            projection: None,
            limit: None,
            skip: None,
        }
    }

    pub(super) fn filter(&self) -> Document {
        combine_filters(&self.filters)
    }

    pub(super) fn push_filter(&mut self, d: Document) {
        self.filters.push(d);
    }
}

/// The fluent query builder returned by `collection:where(...)` / `:select(...)`.
#[derive(Clone)]
pub(super) struct QueryBuilder {
    pub(super) state: Arc<Mutex<MongoQuery>>,
}

impl QueryBuilder {
    pub(super) fn build(&self) -> MongoQuery {
        self.state.lock().unwrap().clone()
    }
}

impl UserData for QueryBuilder {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        // :where({ done = 0 }) ou :where("age", ">", 30)
        methods.add_function(
            "where",
            |lua, (ud, first, op, val): (AnyUserData, Value, Option<String>, Option<Value>)| {
                let qb = ud.borrow::<QueryBuilder>()?;
                match first {
                    Value::Table(tbl) => {
                        let d = lua_filter_to_bson(lua, &tbl)?;
                        validate_filter(&d, qb.state.lock().unwrap().pool.allow_server_side_js)
                            .map_err(mlua::Error::RuntimeError)?;
                        qb.state.lock().unwrap().push_filter(d);
                    }
                    Value::String(col_s) => {
                        let col = col_s.to_str()?.to_string();
                        validate_field(&col)?;
                        let operator = op.unwrap_or_else(|| "=".to_string());
                        let v = val.unwrap_or(Value::Nil);
                        let d = build_comparison(lua, &col, &operator, v)?;
                        qb.state.lock().unwrap().push_filter(d);
                    }
                    _ => {
                        return Err(mlua::Error::RuntimeError(
                            "where() expects a table or (column, op, value)".into(),
                        ));
                    }
                }
                drop(qb);
                Ok(ud)
            },
        );

        // :where_like("title", "%orb%")
        methods.add_function(
            "where_like",
            |_, (ud, col, pattern): (AnyUserData, String, String)| {
                validate_field(&col)?;
                let mut ops = Document::new();
                ops.insert("$regex", regex_value(&like_to_regex(&pattern), ""));
                let mut d = Document::new();
                d.insert(col, Bson::Document(ops));
                ud.borrow::<QueryBuilder>()?
                    .state
                    .lock()
                    .unwrap()
                    .push_filter(d);
                Ok(ud)
            },
        );

        // :where_regex("title", "^orb", "i")
        methods.add_function(
            "where_regex",
            |_, (ud, col, pattern, opts): (AnyUserData, String, String, Option<String>)| {
                validate_field(&col)?;
                let mut ops = Document::new();
                ops.insert(
                    "$regex",
                    regex_value(&pattern, opts.as_deref().unwrap_or("")),
                );
                let mut d = Document::new();
                d.insert(col, Bson::Document(ops));
                ud.borrow::<QueryBuilder>()?
                    .state
                    .lock()
                    .unwrap()
                    .push_filter(d);
                Ok(ud)
            },
        );

        // :where_or_like({ "title", "description" }, "%orb%")
        methods.add_function(
            "where_or_like",
            |_, (ud, cols, pattern): (AnyUserData, Table, String)| {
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
                if !branches.is_empty() {
                    let mut d = Document::new();
                    d.insert("$or", Bson::Array(branches));
                    ud.borrow::<QueryBuilder>()?
                        .state
                        .lock()
                        .unwrap()
                        .push_filter(d);
                }
                Ok(ud)
            },
        );

        // :order_by("created_at", "desc")
        methods.add_function(
            "order_by",
            |_, (ud, col, dir): (AnyUserData, String, Option<String>)| {
                validate_field(&col)?;
                let d = dir
                    .unwrap_or_else(|| "asc".to_string())
                    .to_ascii_lowercase();
                let value = match d.as_str() {
                    "asc" | "1" => Bson::Int32(1),
                    "desc" | "-1" => Bson::Int32(-1),
                    other => {
                        return Err(mlua::Error::RuntimeError(format!(
                            "order_by direction must be 'asc' or 'desc', got '{other}'"
                        )));
                    }
                };
                ud.borrow::<QueryBuilder>()?
                    .state
                    .lock()
                    .unwrap()
                    .sort
                    .insert(col, value);
                Ok(ud)
            },
        );

        // :select("name", "email") — restricts the returned fields.
        methods.add_function("select", |_, (ud, args): (AnyUserData, MultiValue)| {
            let mut projection = Document::new();
            for arg in args {
                match arg {
                    Value::String(s) => {
                        let col = s.to_str()?.to_string();
                        validate_field(&col)?;
                        projection.insert(col, Bson::Int32(1));
                    }
                    Value::Table(t) => {
                        let len = t.raw_len();
                        for i in 1..=len {
                            let s: String = t.raw_get(i)?;
                            validate_field(&s)?;
                            projection.insert(s, Bson::Int32(1));
                        }
                    }
                    other => {
                        return Err(mlua::Error::RuntimeError(format!(
                            "select() expects field names, got {other:?}"
                        )));
                    }
                }
            }
            ud.borrow::<QueryBuilder>()?
                .state
                .lock()
                .unwrap()
                .projection = Some(projection);
            Ok(ud)
        });

        methods.add_function("limit", |_, (ud, n): (AnyUserData, u64)| {
            ud.borrow::<QueryBuilder>()?.state.lock().unwrap().limit = Some(n);
            Ok(ud)
        });

        methods.add_function("offset", |_, (ud, n): (AnyUserData, u64)| {
            ud.borrow::<QueryBuilder>()?.state.lock().unwrap().skip = Some(n);
            Ok(ud)
        });

        methods.add_async_method("all", |lua, this, ()| async move {
            let q = this.build();
            let sort = if q.sort.is_empty() {
                None
            } else {
                Some(q.sort.clone())
            };
            let filter = q.filter();
            let docs = q
                .pool
                .call_async(
                    q.db,
                    q.coll,
                    Action::Find {
                        filter,
                        sort,
                        projection: q.projection,
                        limit: q.limit.or(Some(q.pool.default_limit)),
                        skip: q.skip,
                    },
                )
                .await
                .map_err(mlua::Error::RuntimeError)?;
            bson_docs_to_lua(&lua, &bson_array_docs(&docs))
        });

        methods.add_async_method("first", |lua, this, ()| async move {
            let mut q = this.build();
            q.limit = Some(1);
            let sort = if q.sort.is_empty() {
                None
            } else {
                Some(q.sort.clone())
            };
            let filter = q.filter();
            let docs = q
                .pool
                .call_async(
                    q.db,
                    q.coll,
                    Action::Find {
                        filter,
                        sort,
                        projection: q.projection,
                        limit: q.limit.or(Some(q.pool.default_limit)),
                        skip: q.skip,
                    },
                )
                .await
                .map_err(mlua::Error::RuntimeError)?;
            let docs = bson_array_docs(&docs);
            if docs.is_empty() {
                Ok(Value::Nil)
            } else {
                Ok(Value::Table(bson_to_lua(&lua, &docs[0])?))
            }
        });

        methods.add_async_method("count", |_, this, ()| async move {
            let q = this.build();
            let filter = q.filter();
            let n = q
                .pool
                .call_async(q.db, q.coll, Action::Count { filter })
                .await
                .map_err(mlua::Error::RuntimeError)?;
            Ok(bson_as_u64(&n))
        });
    }
}

/// Builds `{ col: { $op: value } }` for the SQL-style `where(col, op, value)`.
pub(super) fn build_comparison(
    lua: &Lua,
    col: &str,
    operator: &str,
    val: Value,
) -> LuaResult<Document> {
    let upper = operator.to_ascii_uppercase();
    let mut ops = Document::new();

    if upper == "LIKE" {
        let pattern = match val {
            Value::String(s) => s.to_str()?.to_string(),
            other => {
                return Err(mlua::Error::RuntimeError(format!(
                    "LIKE expects a string pattern, got {other:?}"
                )));
            }
        };
        ops.insert("$regex", regex_value(&like_to_regex(&pattern), ""));
    } else {
        let bson_op = sql_operator_to_bson(operator).ok_or_else(|| {
            mlua::Error::RuntimeError(format!("ob:mongo unsupported operator '{operator}'"))
        })?;
        let value = lua_to_bson(lua, &val)?;
        ops.insert(bson_op, value);
    }

    let mut d = Document::new();
    d.insert(col, Bson::Document(ops));
    Ok(d)
}
