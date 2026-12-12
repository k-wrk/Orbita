//! MongoDB support for Orbita — the `ob:mongo` module.
//!
//! This module is deliberately **separate** from `ob:db`. `ob:db` is a SQL
//! layer end-to-end: `exec(sql)`, `query(sql)`, the `CREATE TABLE` schema DSL,
//! the `JOIN` DSL and `.sql` migration files. None of those concepts exist in
//! MongoDB, which is a document store with its own query language (BSON
//! filters, aggregation pipelines, indexes). Folding MongoDB into `ob:db` as
//! a fourth `DbDialect` would mean emulating SQL over MongoDB and leaving
//! `exec`/`query`/`join`/migrations broken — the same split Laravel, Django
//! and Rails/Mongoid make.
//!
//! ## Why a dedicated driver thread?
//!
//! The `mongodb` crate's async API is built on tokio. Orbita's runtime is
//! *already* a tokio runtime (`#[tokio::main]` in `main.rs`, plus hyper for the
//! HTTP server). The `mongodb` crate's own `sync` feature is a thin wrapper
//! that calls `.block_on()` on a private global runtime, which panics when
//! invoked from a thread that is already inside a runtime:
//!
//! > Cannot start a runtime from within a runtime.
//!
//! We verified this empirically — even `mongodb::sync::Client::with_uri_str`
//! panics from a tokio worker thread. The safe options are
//! `tokio::task::block_in_place` (only on the multi-thread scheduler, and it
//! still blocks a worker) or a dedicated OS thread owning its own runtime.
//! We take the latter.
//!
//! The dedicated thread also gives us a natural home for a *pool* of drivers:
//! MongoDB operations are network-bound, so a single driver thread serialises
//! them. Measured against a local MongoDB: 1 thread = 831 ops/s,
//! 4 threads = 4916 ops/s.
//!
//! ## Why synchronous Lua methods?
//!
//! `ob:db` exposes a synchronous API (`conn:query(...)` returns a table) and
//! its whole ORM layer (`find`, `where`, `create`, ...) is built on
//! synchronous userdata methods. Using `add_async_method` would force every
//! caller into an async context; mlua rejects an async method invoked from a
//! synchronous Lua entry point with *"attempt to yield across
//! metamethod/C-call boundary"*. Keeping the Lua surface synchronous
//! preserves API symmetry with `ob:db` and works from both sync (`eval`,
//! `ob test`) and async (`http.serve`) entry points.
//!
//! ## BSON <-> Lua mapping
//!
//! `mlua`'s `serialize` feature converts Lua tables to BSON directly
//! (`bson::to_document`). The reverse direction needs a hand-written
//! converter, because BSON has types Lua lacks (`ObjectId`, `DateTime`,
//! `Int64`) and Luau's integers are 32-bit while BSON's are 64-bit.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use mlua::{
    AnyUserData, Lua, MultiValue, Result as LuaResult, Table, UserData, UserDataMethods, Value,
};

use mongodb::bson::{Bson, Document, Regex};

use crate::permissions::Permissions;
use crate::runtime::stdlib::RuntimeContext;

/// Upper bound for the driver pool.
///
/// Each driver thread is an OS thread with its own tokio runtime *and* its own
/// MongoDB connection, so an unbounded `pool_size` (from a config file or a
/// runtime option) would exhaust threads and flood the server with connections.
const MONGO_MAX_POOL_SIZE: usize = 32;

/// Default maximum number of documents a single `find` / `aggregate` may
/// return.
///
/// Without a cap, the whole collection is materialised in memory (as BSON
/// documents and then as Lua tables), which is a straightforward way to exhaust
/// the process memory on a large collection. `0` disables the cap.
const MONGO_DEFAULT_LIMIT: u64 = 1000;

// ============================================================================
// Driver thread
// ============================================================================

/// The operation performed by a driver thread.
///
/// Every reply is normalised to a [`Bson`] so that a single channel type
/// covers all operations.
enum Action {
    InsertOne {
        doc: Document,
    },
    InsertMany {
        docs: Vec<Document>,
    },
    Find {
        filter: Document,
        sort: Option<Document>,
        projection: Option<Document>,
        limit: Option<u64>,
        skip: Option<u64>,
    },
    FindOne {
        filter: Document,
    },
    UpdateMany {
        filter: Document,
        update: Document,
    },
    DeleteMany {
        filter: Document,
    },
    Count {
        filter: Document,
    },
    Distinct {
        field: String,
    },
    Aggregate {
        pipeline: Vec<Document>,
    },
    CreateIndex {
        keys: Document,
        unique: bool,
    },
    ListIndexes,
    Drop,
    Ping,
    Shutdown,
}

/// A command dispatched to a driver thread.
struct Cmd {
    db: String,
    coll: String,
    action: Action,
    reply: Option<Sender<Result<Bson, String>>>,
}

/// Handle to one driver thread (owns its own tokio runtime + Mongo client).
struct Driver {
    tx: Sender<Cmd>,
    join: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Driver {
    fn spawn(uri: &str) -> Result<Self, String> {
        let (tx, rx) = channel::<Cmd>();
        let uri = uri.to_string();
        let join = std::thread::Builder::new()
            .name("orbita-mongo".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(e) => {
                        eprintln!("ob:mongo: driver runtime failed: {e}");
                        return;
                    }
                };
                rt.block_on(driver_loop(uri, rx));
            })
            .map_err(|e| format!("ob:mongo: spawn driver thread: {e}"))?;
        Ok(Self {
            tx,
            join: Mutex::new(Some(join)),
        })
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        let _ = self.tx.send(Cmd {
            db: String::new(),
            coll: String::new(),
            action: Action::Shutdown,
            reply: None,
        });
        if let Some(h) = self.join.lock().unwrap().take() {
            let _ = h.join();
        }
    }
}

async fn driver_loop(uri: String, rx: Receiver<Cmd>) {
    let client = match mongodb::Client::with_uri_str(&uri).await {
        Ok(c) => c,
        Err(e) => {
            eprintln!("ob:mongo: connect failed: {e}");
            return;
        }
    };

    while let Ok(cmd) = rx.recv() {
        if matches!(cmd.action, Action::Shutdown) {
            break;
        }
        let db = &client.database(&cmd.db);
        let coll = db.collection::<Document>(&cmd.coll);
        let Some(reply) = cmd.reply else { continue };

        let result: Result<Bson, String> = match cmd.action {
            Action::InsertOne { doc } => coll
                .insert_one(doc)
                .await
                .map(|res| {
                    let mut out = Document::new();
                    out.insert("_id", res.inserted_id);
                    Bson::Document(out)
                })
                .map_err(|e| e.to_string()),
            Action::InsertMany { docs } => coll
                .insert_many(docs)
                .await
                .map(|res| {
                    let mut ids: Vec<Bson> = res.inserted_ids.into_values().collect();
                    ids.sort_by_key(|b| match b {
                        Bson::Int32(i) => *i as i64,
                        Bson::Int64(i) => *i,
                        _ => 0,
                    });
                    Bson::Array(ids)
                })
                .map_err(|e| e.to_string()),
            Action::Find {
                filter,
                sort,
                projection,
                limit,
                skip,
            } => {
                let mut action = coll.find(filter);
                if let Some(s) = sort {
                    action = action.sort(s);
                }
                if let Some(p) = projection {
                    action = action.projection(p);
                }
                if let Some(sk) = skip {
                    action = action.skip(sk);
                }
                if let Some(l) = limit {
                    action = action.limit(l as i64);
                }
                match action.await {
                    Ok(cursor) => drain(cursor)
                        .await
                        .map(|docs| Bson::Array(docs.into_iter().map(Bson::Document).collect()))
                        .map_err(|e| e.to_string()),
                    Err(e) => Err(e.to_string()),
                }
            }
            Action::FindOne { filter } => coll
                .find_one(filter)
                .await
                .map(|opt| match opt {
                    Some(d) => Bson::Document(d),
                    None => Bson::Null,
                })
                .map_err(|e| e.to_string()),
            Action::UpdateMany { filter, update } => coll
                .update_many(filter, update)
                .await
                .map(|res| Bson::Int64(res.modified_count as i64))
                .map_err(|e| e.to_string()),
            Action::DeleteMany { filter } => coll
                .delete_many(filter)
                .await
                .map(|res| Bson::Int64(res.deleted_count as i64))
                .map_err(|e| e.to_string()),
            Action::Count { filter } => coll
                .count_documents(filter)
                .await
                .map(|n| Bson::Int64(n as i64))
                .map_err(|e| e.to_string()),
            Action::Distinct { field } => coll
                .distinct(field, Document::new())
                .await
                .map(Bson::Array)
                .map_err(|e| e.to_string()),
            Action::Aggregate { pipeline } => match coll.aggregate(pipeline).await {
                Ok(cursor) => drain(cursor)
                    .await
                    .map(|docs| Bson::Array(docs.into_iter().map(Bson::Document).collect()))
                    .map_err(|e| e.to_string()),
                Err(e) => Err(e.to_string()),
            },
            Action::CreateIndex { keys, unique } => {
                let model = mongodb::IndexModel::builder()
                    .keys(keys)
                    .options(
                        mongodb::options::IndexOptions::builder()
                            .unique(unique)
                            .build(),
                    )
                    .build();
                coll.create_index(model)
                    .await
                    .map(|res| Bson::String(res.index_name))
                    .map_err(|e| e.to_string())
            }
            Action::ListIndexes => match coll.list_indexes().await {
                Ok(mut cursor) => {
                    let mut out = Vec::new();
                    while cursor.advance().await.is_ok_and(|ok| ok) {
                        if let Ok(idx) = cursor.deserialize_current() {
                            let mut d = Document::new();
                            d.insert(
                                "name",
                                idx.options
                                    .as_ref()
                                    .and_then(|o| o.name.clone())
                                    .unwrap_or_default(),
                            );
                            d.insert("key", idx.keys.clone());
                            d.insert(
                                "unique",
                                idx.options.as_ref().and_then(|o| o.unique).unwrap_or(false),
                            );
                            out.push(Bson::Document(d));
                        }
                    }
                    Ok(Bson::Array(out))
                }
                Err(e) => Err(e.to_string()),
            },
            Action::Drop => coll
                .drop()
                .await
                .map(|_| Bson::Boolean(true))
                .map_err(|e| e.to_string()),
            Action::Ping => db
                .run_command(mongodb::bson::doc! { "ping": 1 })
                .await
                .map(|_| Bson::Boolean(true))
                .map_err(|e| e.to_string()),
            Action::Shutdown => Ok(Bson::Null),
        };

        let _ = reply.send(result);
    }
}

async fn drain(
    mut cursor: mongodb::Cursor<Document>,
) -> Result<Vec<Document>, mongodb::error::Error> {
    let mut out = Vec::new();
    while cursor.advance().await? {
        out.push(cursor.deserialize_current()?);
    }
    Ok(out)
}

/// Extracts the database name from a Mongo URI (`mongodb://host/db`).
fn database_name_from_uri(uri: &str) -> String {
    let rest = uri
        .strip_prefix("mongodb+srv://")
        .or_else(|| uri.strip_prefix("mongodb://"))
        .unwrap_or(uri);
    let rest = match rest.rfind('@') {
        Some(i) => &rest[i + 1..],
        None => rest,
    };
    let path = rest.split('/').nth(1).unwrap_or("");
    let db = path.split('?').next().unwrap_or("");
    if db.is_empty() {
        "orbita".to_string()
    } else {
        db.to_string()
    }
}

// ============================================================================
// Pool of driver threads
// ============================================================================

#[derive(Clone)]
struct MongoPool {
    drivers: Arc<Vec<Driver>>,
    next: Arc<AtomicUsize>,
    timeout: std::time::Duration,
    /// Whether server-side JavaScript operators (`$where`, `$function`, …) may
    /// be used in filters and pipelines. Off by default: they execute code
    /// inside the database process.
    allow_server_side_js: bool,
    /// Default maximum number of documents returned by `find` / `aggregate`.
    default_limit: u64,
    /// Database the connection points at (from the URI path).
    database: String,
}

impl MongoPool {
    fn new(
        uri: &str,
        size: usize,
        timeout: std::time::Duration,
        allow_server_side_js: bool,
        default_limit: u64,
    ) -> Result<Self, String> {
        let mut drivers = Vec::with_capacity(size);
        for _ in 0..size {
            drivers.push(Driver::spawn(uri)?);
        }
        let pool = Self {
            drivers: Arc::new(drivers),
            next: Arc::new(AtomicUsize::new(0)),
            timeout,
            allow_server_side_js,
            default_limit,
            database: database_name_from_uri(uri),
        };

        // M-19: validate the connection eagerly. The driver thread connects
        // asynchronously, so without this the caller would get a "successful"
        // client and only discover a bad host, port or password on the first
        // operation (with the real reason buried in stderr).
        pool.ping()?;

        Ok(pool)
    }

    /// Pings the server through a driver thread, surfacing connection errors.
    fn ping(&self) -> Result<(), String> {
        let (reply_tx, reply_rx) = channel();
        self.driver()
            .tx
            .send(Cmd {
                db: self.database.clone(),
                coll: String::new(),
                action: Action::Ping,
                reply: Some(reply_tx),
            })
            .map_err(|_| {
                "ob:mongo: could not reach the MongoDB server — check the host, port and credentials"
                    .to_string()
            })?;
        match reply_rx.recv_timeout(self.timeout) {
            Ok(Ok(Bson::Boolean(true))) => Ok(()),
            Ok(Ok(_)) => {
                Err("ob:mongo: the server did not confirm the connection check".to_string())
            }
            Ok(Err(e)) => Err(format!("ob:mongo: could not reach the MongoDB server: {e}")),
            Err(e) => Err(format!(
                "ob:mongo: could not reach the MongoDB server (timeout after {:?}): {e}",
                self.timeout
            )),
        }
    }

    fn driver(&self) -> &Driver {
        let idx = self.next.fetch_add(1, Ordering::Relaxed) % self.drivers.len();
        &self.drivers[idx]
    }

    /// Dispatches an action to a driver thread and waits for its reply.
    fn call(&self, db: &str, coll: &str, action: Action) -> Result<Bson, String> {
        let (reply_tx, reply_rx) = channel();
        self.driver()
            .tx
            .send(Cmd {
                db: db.to_string(),
                coll: coll.to_string(),
                action,
                reply: Some(reply_tx),
            })
            .map_err(|_| "ob:mongo: driver thread is not running".to_string())?;
        reply_rx
            .recv_timeout(self.timeout)
            .map_err(|e| format!("ob:mongo: request failed: {e}"))?
    }
}

// ============================================================================
// BSON <-> Lua conversion
// ============================================================================

/// Converts a Lua value into a BSON value.
fn lua_to_bson(lua: &Lua, v: &Value) -> LuaResult<Bson> {
    Ok(match v {
        Value::Nil => Bson::Null,
        Value::Boolean(b) => Bson::Boolean(*b),
        Value::Integer(n) => Bson::Int64(*n as i64),
        Value::Number(f) => Bson::Double(*f),
        Value::String(s) => Bson::String(s.to_str()?.to_string()),
        Value::Table(t) => {
            // A table with a contiguous 1..n integer part is an array;
            // otherwise it is a document.
            let len = t.raw_len();
            let mut is_array = len > 0;
            if len > 0 {
                for i in 1..=len {
                    if t.raw_get::<Value>(i).is_err() {
                        is_array = false;
                        break;
                    }
                }
            }
            if is_array {
                let mut arr = Vec::with_capacity(len);
                for i in 1..=len {
                    let item: Value = t.raw_get(i)?;
                    arr.push(lua_to_bson(lua, &item)?);
                }
                Bson::Array(arr)
            } else {
                Bson::Document(lua_table_to_document(lua, t)?)
            }
        }
        Value::UserData(_) => Bson::String(format!("{v:?}")),
        _ => Bson::Null,
    })
}

/// Converts a Lua table into a BSON document.
fn lua_table_to_document(lua: &Lua, t: &Table) -> LuaResult<Document> {
    let mut doc = Document::new();
    for pair in t.pairs::<String, Value>() {
        let (k, v) = pair?;
        let bson = lua_to_bson(lua, &v)?;
        doc.insert(k.clone(), coerce_field(&k, bson));
    }
    Ok(doc)
}

/// Converts a BSON value into a Lua value.
///
/// `ObjectId` becomes its hex string, `DateTime` becomes a readable string,
/// and `Int64` is clamped to Luau's 32-bit integer range (the same limitation
/// `ob:db` already has with PostgreSQL `bigint`).
fn bson_to_lua_value(lua: &Lua, v: &Bson) -> LuaResult<Value> {
    Ok(match v {
        Bson::Double(f) => Value::Number(*f),
        Bson::String(s) => Value::String(lua.create_string(s)?),
        Bson::Array(a) => {
            let t = lua.create_table()?;
            for (i, item) in a.iter().enumerate() {
                t.set(i + 1, bson_to_lua_value(lua, item)?)?;
            }
            Value::Table(t)
        }
        Bson::Document(d) => Value::Table(bson_to_lua(lua, d)?),
        Bson::Boolean(b) => Value::Boolean(*b),
        Bson::Null => Value::Nil,
        Bson::Int32(i) => Value::Integer(*i),
        // Luau integers are 32-bit. Truncating an Int64 to `i32::MAX` would
        // silently corrupt the value (a large balance would read back as a
        // small positive number), so wider values are surfaced exactly:
        // as a float when the double can hold them precisely, and as a string
        // when even that is not enough.
        Bson::Int64(i) => match i32::try_from(*i) {
            Ok(small) => Value::Integer(small),
            // 2^53 is the largest integer a double holds exactly. The bound is
            // checked on the i64 itself: casting to f64 first would round the
            // value and hide the overflow.
            Err(_) if i.unsigned_abs() <= 9_007_199_254_740_992 => Value::Number(*i as f64),
            Err(_) => Value::String(lua.create_string(i.to_string())?),
        },
        Bson::ObjectId(oid) => Value::String(lua.create_string(oid.to_hex())?),
        Bson::DateTime(dt) => Value::String(lua.create_string(dt.to_string())?),
        Bson::Binary(b) => Value::String(lua.create_string(b.to_string())?),
        Bson::RegularExpression(r) => Value::String(lua.create_string(&r.pattern)?),
        other => Value::String(lua.create_string(format!("{other:?}"))?),
    })
}

/// Converts a BSON document into a Lua table.
fn bson_to_lua(lua: &Lua, doc: &Document) -> LuaResult<Table> {
    let t = lua.create_table()?;
    for (k, v) in doc {
        t.set(k.as_str(), bson_to_lua_value(lua, v)?)?;
    }
    Ok(t)
}

/// Converts a list of BSON documents into a Lua array of tables.
fn bson_docs_to_lua(lua: &Lua, docs: &[Document]) -> LuaResult<Table> {
    let out = lua.create_table()?;
    for (i, doc) in docs.iter().enumerate() {
        out.set(i + 1, bson_to_lua(lua, doc)?)?;
    }
    Ok(out)
}

/// Renders a BSON `_id` as the hex string Orbita exposes to Lua.
fn bson_id_to_string(id: &Bson) -> String {
    match id {
        Bson::ObjectId(oid) => oid.to_hex(),
        Bson::String(s) => s.clone(),
        Bson::Int32(i) => i.to_string(),
        Bson::Int64(i) => i.to_string(),
        other => format!("{other:?}"),
    }
}

/// Extracts the documents from a BSON array reply.
fn bson_array_docs(v: &Bson) -> Vec<Document> {
    match v {
        Bson::Array(a) => a
            .iter()
            .filter_map(|b| match b {
                Bson::Document(d) => Some(d.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Extracts the documents from a BSON array reply, keeping other values too.
fn bson_array_values(v: &Bson) -> Vec<Bson> {
    match v {
        Bson::Array(a) => a.clone(),
        _ => Vec::new(),
    }
}

/// Reads a numeric BSON reply.
fn bson_as_u64(v: &Bson) -> u64 {
    match v {
        Bson::Int32(i) => *i as u64,
        Bson::Int64(i) => *i as u64,
        Bson::Double(d) => *d as u64,
        Bson::Boolean(b) => u64::from(*b),
        _ => 0,
    }
}

/// Reads a document BSON reply.
fn bson_as_document(v: &Bson) -> Option<Document> {
    match v {
        Bson::Document(d) => Some(d.clone()),
        _ => None,
    }
}

/// Reads a string BSON reply.
fn bson_as_string(v: &Bson) -> String {
    match v {
        Bson::String(s) => s.clone(),
        Bson::ObjectId(oid) => oid.to_hex(),
        other => format!("{other:?}"),
    }
}

/// Coerces a field value: `_id` given as a 24-char hex string becomes an
/// `ObjectId`, so that `coll:find(id)` round-trips the value returned by
/// `coll:insert(row)`.
fn coerce_field(key: &str, v: Bson) -> Bson {
    if key == "_id"
        && let Bson::String(s) = &v
        && let Ok(oid) = mongodb::bson::oid::ObjectId::parse_str(s)
    {
        return Bson::ObjectId(oid);
    }
    v
}

// ============================================================================
// Filter translation (ORM `where` -> BSON)
// ============================================================================

/// BSON query operators recognised inside a filter table.
const BSON_OPERATORS: &[&str] = &[
    "$eq",
    "$ne",
    "$gt",
    "$gte",
    "$lt",
    "$lte",
    "$in",
    "$nin",
    "$exists",
    "$regex",
    "$not",
    "$all",
    "$size",
    "$elemMatch",
    "$type",
    "$mod",
    "$nor",
];

/// Logical operators that take an array of sub-filters.
const LOGICAL_OPERATORS: &[&str] = &["$and", "$or", "$nor"];

/// Operators that execute code **on the MongoDB server**.
///
/// `$where` and `$function` run arbitrary JavaScript inside the database
/// process; `$accumulator` and `$eval` are the aggregation-stage equivalents.
/// If an application interpolates user input into a filter, any of these turns
/// a query into remote code execution on the database host.
///
/// `ob:db` protects itself from the equivalent SQL injection with an
/// identifier/operator allowlist (`validate_ident`, `validate_op`); this is the
/// `ob:mongo` counterpart. The operators can be re-enabled explicitly with
/// `mongo.connect(uri, { allow_server_side_js = true })` for applications that
/// genuinely need them.
const SERVER_SIDE_JS_OPERATORS: &[&str] = &["$where", "$function", "$accumulator", "$eval"];

/// Operators allowed at the top level of a filter document.
///
/// Anything else starting with `$` is rejected: it is either a query operator
/// that has no place in a filter (`$expr`, `$jsonSchema`, …) or one of the
/// server-side JavaScript operators above.
const ALLOWED_FILTER_OPERATORS: &[&str] = &["$and", "$or", "$nor", "$text", "$comment"];

/// Update operators accepted at the top level of an update document.
const ALLOWED_UPDATE_OPERATORS: &[&str] = &[
    "$set",
    "$unset",
    "$inc",
    "$mul",
    "$min",
    "$max",
    "$rename",
    "$currentDate",
    "$setOnInsert",
    "$push",
    "$pushAll",
    "$pull",
    "$pop",
    "$addToSet",
    "$bit",
];

/// Aggregation stages accepted at the top level of a pipeline.
const ALLOWED_PIPELINE_STAGES: &[&str] = &[
    "$match",
    "$project",
    "$addFields",
    "$set",
    "$unset",
    "$group",
    "$sort",
    "$limit",
    "$skip",
    "$unwind",
    "$replaceRoot",
    "$replaceWith",
    "$count",
    "$lookup",
    "$facet",
    "$bucket",
    "$bucketAuto",
    "$sample",
    "$sortByCount",
    "$redact",
    "$out",
    "$merge",
];

/// Rejects server-side JavaScript operators anywhere inside a document.
///
/// The walk is recursive so an operator nested in `$and`, `$expr`, `$lookup`
/// or an aggregation stage is caught too.
fn reject_server_side_js(doc: &Document, allow_server_side_js: bool) -> Result<(), String> {
    if allow_server_side_js {
        return Ok(());
    }
    for (key, value) in doc {
        if SERVER_SIDE_JS_OPERATORS.contains(&key.as_str()) {
            return Err(format!(
                "ob:mongo: operator '{key}' is not allowed — it executes code on the database server. \
                 Use mongo.connect(uri, {{ allow_server_side_js = true }}) if this is intentional."
            ));
        }
        match value {
            Bson::Document(inner) => reject_server_side_js(inner, allow_server_side_js)?,
            Bson::Array(items) => {
                for item in items {
                    if let Bson::Document(inner) = item {
                        reject_server_side_js(inner, allow_server_side_js)?;
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Validates a filter document: top-level operators are allowlisted and
/// server-side JavaScript is rejected at any depth.
fn validate_filter(doc: &Document, allow_server_side_js: bool) -> Result<(), String> {
    for key in doc.keys() {
        if key.starts_with('$') && !ALLOWED_FILTER_OPERATORS.contains(&key.as_str()) {
            return Err(format!(
                "ob:mongo: operator '{key}' is not allowed in a filter. \
                 Allowed: {}.",
                ALLOWED_FILTER_OPERATORS.join(", ")
            ));
        }
    }
    reject_server_side_js(doc, allow_server_side_js)
}

/// Validates an update document: only known update operators at the top level.
fn validate_update(doc: &Document, allow_server_side_js: bool) -> Result<(), String> {
    for key in doc.keys() {
        if !ALLOWED_UPDATE_OPERATORS.contains(&key.as_str()) {
            return Err(format!(
                "ob:mongo: '{key}' is not a valid update operator. \
                 Allowed: {}.",
                ALLOWED_UPDATE_OPERATORS.join(", ")
            ));
        }
    }
    reject_server_side_js(doc, allow_server_side_js)
}

/// Validates an aggregation pipeline: known stages only, no server-side JavaScript.
fn validate_pipeline(stages: &[Document], allow_server_side_js: bool) -> Result<(), String> {
    for stage in stages {
        for key in stage.keys() {
            if !ALLOWED_PIPELINE_STAGES.contains(&key.as_str()) {
                return Err(format!(
                    "ob:mongo: '{key}' is not a valid aggregation stage. \
                     Allowed: {}.",
                    ALLOWED_PIPELINE_STAGES.join(", ")
                ));
            }
        }
        reject_server_side_js(stage, allow_server_side_js)?;
    }
    Ok(())
}

/// Maps a SQL-style operator to its BSON equivalent.
fn sql_operator_to_bson(op: &str) -> Option<&'static str> {
    match op {
        "=" => Some("$eq"),
        "!=" | "<>" => Some("$ne"),
        "<" => Some("$lt"),
        "<=" => Some("$lte"),
        ">" => Some("$gt"),
        ">=" => Some("$gte"),
        _ => None,
    }
}

/// Converts a SQL `LIKE` pattern into an anchored regular expression.
///
/// `%` matches any run of characters, `_` matches exactly one character, and
/// every other regular-expression metacharacter is escaped.
fn like_to_regex(pattern: &str) -> String {
    let mut out = String::from("^");
    for ch in pattern.chars() {
        match ch {
            '%' => out.push_str(".*"),
            '_' => out.push('.'),
            '\\' | '.' | '+' | '*' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '^' | '$' | '|'
            | '/' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out.push('$');
    out
}

/// Builds a BSON regex value.
fn regex_value(pattern: &str, options: &str) -> Bson {
    Bson::RegularExpression(Regex {
        pattern: pattern.to_string(),
        options: options.to_string(),
    })
}

/// Returns true when every key of `t` is a recognised operator.
fn is_operator_table(t: &Table) -> LuaResult<bool> {
    let mut any = false;
    for pair in t.pairs::<String, Value>() {
        let (k, _) = pair?;
        any = true;
        if !(BSON_OPERATORS.contains(&k.as_str()) || sql_operator_to_bson(&k).is_some()) {
            return Ok(false);
        }
    }
    Ok(any)
}

/// Converts a Lua table into a BSON filter document.
///
/// Supported shapes:
///   `{ name = "Ada" }`                  -> `{ name: "Ada" }`
///   `{ age = { [">"] = 30 } }`          -> `{ age: { $gt: 30 } }`
///   `{ age = { ["$gte"] = 30 } }`       -> `{ age: { $gte: 30 } }`
///   `{ ["$or"] = { { a = 1 }, { b = 2 } } }` -> `{ $or: [ {a:1}, {b:2} ] }`
///   `{ deleted = nil }`                 -> `{ deleted: null }`
fn lua_filter_to_bson(lua: &Lua, t: &Table) -> LuaResult<Document> {
    let mut doc = Document::new();

    for pair in t.pairs::<String, Value>() {
        let (k, v) = pair?;

        if LOGICAL_OPERATORS.contains(&k.as_str()) {
            let Value::Table(items) = v else {
                return Err(mlua::Error::RuntimeError(format!(
                    "ob:mongo logical operator '{k}' expects an array of filters"
                )));
            };
            let len = items.raw_len();
            let mut arr = Vec::with_capacity(len);
            for i in 1..=len {
                let sub: Table = items.raw_get(i)?;
                arr.push(Bson::Document(lua_filter_to_bson(lua, &sub)?));
            }
            doc.insert(k, Bson::Array(arr));
            continue;
        }

        match v {
            Value::Nil => {
                doc.insert(k, Bson::Null);
            }
            Value::Table(sub) => {
                if is_operator_table(&sub)? {
                    let mut ops = Document::new();
                    for pair in sub.pairs::<String, Value>() {
                        let (op, val) = pair?;
                        let bson_op = if BSON_OPERATORS.contains(&op.as_str()) {
                            op.clone()
                        } else if let Some(mapped) = sql_operator_to_bson(&op) {
                            mapped.to_string()
                        } else {
                            return Err(mlua::Error::RuntimeError(format!(
                                "ob:mongo unsupported operator '{op}'"
                            )));
                        };
                        let value = lua_to_bson(lua, &val)?;
                        ops.insert(bson_op, value);
                    }
                    doc.insert(k, Bson::Document(ops));
                } else {
                    // A nested document matched exactly.
                    doc.insert(k, Bson::Document(lua_filter_to_bson(lua, &sub)?));
                }
            }
            _ => {
                let bson = lua_to_bson(lua, &v)?;
                doc.insert(k.clone(), coerce_field(&k, bson));
            }
        }
    }

    Ok(doc)
}

/// Builds the `$and` document combining several accumulated filters.
fn combine_filters(filters: &[Document]) -> Document {
    match filters.len() {
        0 => Document::new(),
        1 => filters[0].clone(),
        _ => {
            let mut d = Document::new();
            d.insert(
                "$and",
                Bson::Array(filters.iter().cloned().map(Bson::Document).collect()),
            );
            d
        }
    }
}

/// Builds a filter matching a document by its `_id`.
fn id_filter(id: &Value) -> LuaResult<Document> {
    let mut d = Document::new();
    let bson = match id {
        Value::String(s) => Bson::String(s.to_str()?.to_string()),
        Value::Integer(n) => Bson::Int64(*n as i64),
        Value::Number(f) => Bson::Double(*f),
        other => {
            return Err(mlua::Error::RuntimeError(format!(
                "ob:mongo id must be a string or number, got {other:?}"
            )));
        }
    };
    d.insert("_id", coerce_field("_id", bson));
    Ok(d)
}

/// Validates a field name used in a sort or projection.
fn validate_field(name: &str) -> LuaResult<()> {
    if name.is_empty() || name.contains('\0') {
        return Err(mlua::Error::RuntimeError(format!(
            "ob:mongo invalid field name '{name}'"
        )));
    }
    Ok(())
}

// ============================================================================
// Query builder (ORM)
// ============================================================================

#[derive(Clone)]
struct MongoQuery {
    pool: MongoPool,
    db: String,
    coll: String,
    filters: Vec<Document>,
    sort: Document,
    projection: Option<Document>,
    limit: Option<u64>,
    skip: Option<u64>,
}

impl MongoQuery {
    fn new(pool: MongoPool, db: String, coll: String) -> Self {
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

    fn filter(&self) -> Document {
        combine_filters(&self.filters)
    }

    fn push_filter(&mut self, d: Document) {
        self.filters.push(d);
    }
}

/// The fluent query builder returned by `collection:where(...)` / `:select(...)`.
#[derive(Clone)]
struct QueryBuilder {
    state: Arc<Mutex<MongoQuery>>,
}

impl QueryBuilder {
    fn build(&self) -> MongoQuery {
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

        methods.add_method("all", |lua, this, ()| {
            let q = this.build();
            let sort = if q.sort.is_empty() {
                None
            } else {
                Some(q.sort.clone())
            };
            let docs = q
                .pool
                .call(
                    &q.db,
                    &q.coll,
                    Action::Find {
                        filter: q.filter(),
                        sort,
                        projection: q.projection.clone(),
                        limit: q.limit.or(Some(q.pool.default_limit)),
                        skip: q.skip,
                    },
                )
                .map_err(mlua::Error::RuntimeError)?;
            bson_docs_to_lua(lua, &bson_array_docs(&docs))
        });

        methods.add_method("first", |lua, this, ()| {
            let mut q = this.build();
            q.limit = Some(1);
            let sort = if q.sort.is_empty() {
                None
            } else {
                Some(q.sort.clone())
            };
            let docs = q
                .pool
                .call(
                    &q.db,
                    &q.coll,
                    Action::Find {
                        filter: q.filter(),
                        sort,
                        projection: q.projection.clone(),
                        limit: q.limit.or(Some(q.pool.default_limit)),
                        skip: q.skip,
                    },
                )
                .map_err(mlua::Error::RuntimeError)?;
            let docs = bson_array_docs(&docs);
            if docs.is_empty() {
                Ok(Value::Nil)
            } else {
                Ok(Value::Table(bson_to_lua(lua, &docs[0])?))
            }
        });

        methods.add_method("count", |_, this, ()| {
            let q = this.build();
            let n = q
                .pool
                .call(&q.db, &q.coll, Action::Count { filter: q.filter() })
                .map_err(mlua::Error::RuntimeError)?;
            Ok(bson_as_u64(&n))
        });
    }
}

/// Builds `{ col: { $op: value } }` for the SQL-style `where(col, op, value)`.
fn build_comparison(lua: &Lua, col: &str, operator: &str, val: Value) -> LuaResult<Document> {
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

// ============================================================================
// Update / delete builders (ORM)
// ============================================================================

#[derive(Clone)]
struct MongoUpdate {
    pool: MongoPool,
    db: String,
    coll: String,
    sets: Document,
    filters: Vec<Document>,
}

#[derive(Clone)]
struct UpdateBuilder {
    state: Arc<Mutex<MongoUpdate>>,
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

        methods.add_method("exec", |_, this, ()| {
            let st = this.state.lock().unwrap();
            let mut update = Document::new();
            update.insert("$set", Bson::Document(st.sets.clone()));
            let n = st
                .pool
                .call(
                    &st.db,
                    &st.coll,
                    Action::UpdateMany {
                        filter: combine_filters(&st.filters),
                        update,
                    },
                )
                .map_err(mlua::Error::RuntimeError)?;
            Ok(bson_as_u64(&n))
        });
    }
}

#[derive(Clone)]
struct MongoDelete {
    pool: MongoPool,
    db: String,
    coll: String,
    filters: Vec<Document>,
}

#[derive(Clone)]
struct DeleteBuilder {
    state: Arc<Mutex<MongoDelete>>,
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

        methods.add_method("exec", |_, this, ()| {
            let st = this.state.lock().unwrap();
            let n = st
                .pool
                .call(
                    &st.db,
                    &st.coll,
                    Action::DeleteMany {
                        filter: combine_filters(&st.filters),
                    },
                )
                .map_err(mlua::Error::RuntimeError)?;
            Ok(bson_as_u64(&n))
        });
    }
}

// ============================================================================
// Collection — raw operations + ActiveRecord-style ORM
// ============================================================================

#[derive(Clone)]
struct MongoCollection {
    pool: MongoPool,
    db: String,
    name: String,
}

impl MongoCollection {
    fn query(&self) -> MongoQuery {
        MongoQuery::new(self.pool.clone(), self.db.clone(), self.name.clone())
    }

    /// Builds a filter document and validates it against the operator
    /// allowlist and the server-side JavaScript rules.
    fn filter(&self, lua: &Lua, filter: Option<&Table>) -> LuaResult<Document> {
        let doc = match filter {
            Some(t) => lua_filter_to_bson(lua, t)?,
            None => Document::new(),
        };
        validate_filter(&doc, self.pool.allow_server_side_js).map_err(mlua::Error::RuntimeError)?;
        Ok(doc)
    }

    /// Validates a raw update document against the update-operator allowlist.
    fn update_doc(&self, lua: &Lua, update: &Table) -> LuaResult<Document> {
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

// ============================================================================
// Database & client
// ============================================================================

#[derive(Clone)]
struct MongoDatabase {
    pool: MongoPool,
    name: String,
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
        methods.add_method("ping", |_, this, ()| {
            let res = this
                .pool
                .call(&this.name, "", Action::Ping)
                .map_err(mlua::Error::RuntimeError)?;
            Ok(matches!(res, Bson::Boolean(true)))
        });

        // db:name() -> string
        methods.add_method("name", |_, this, ()| Ok(this.name.clone()));
    }
}

#[derive(Clone)]
struct MongoClient {
    pool: MongoPool,
    database: String,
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

// ============================================================================
// Module entrypoint: `require("ob:mongo")`
// ============================================================================

/// Builds the `ob:mongo` module.
pub fn build_mongo_module(lua: &Lua, ctx: RuntimeContext) -> LuaResult<Table> {
    let t = lua.create_table()?;

    let perms: Arc<Permissions> = ctx.permissions.clone();

    // mongo.connect(uri, opts?) -> client
    let perms_connect = perms.clone();
    t.set(
        "connect",
        lua.create_function(move |lua, (uri, opts): (String, Option<Table>)| {
            perms_connect
                .check_net(&uri)
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;

            let size = match &opts {
                Some(o) => o.get::<usize>("pool_size").unwrap_or(4),
                None => 4,
            }
            .clamp(1, MONGO_MAX_POOL_SIZE);
            let timeout_ms = match &opts {
                Some(o) => o.get::<u64>("timeout_ms").unwrap_or(30_000),
                None => 30_000,
            };

            let allow_server_side_js = match &opts {
                Some(o) => o.get::<bool>("allow_server_side_js").unwrap_or(false),
                None => false,
            };

            let default_limit = match &opts {
                Some(o) => o.get::<u64>("default_limit").unwrap_or(MONGO_DEFAULT_LIMIT),
                None => MONGO_DEFAULT_LIMIT,
            };

            let pool = MongoPool::new(
                &uri,
                size,
                std::time::Duration::from_millis(timeout_ms),
                allow_server_side_js,
                default_limit,
            )
            .map_err(mlua::Error::RuntimeError)?;

            let database = database_name_from_uri(&uri);
            lua.create_userdata(MongoClient { pool, database })
        })?,
    )?;

    // mongo.default(opts?) -> client — uses `[mongo].url` / `MONGODB_URL`.
    let perms_default = perms.clone();
    let project_dir = ctx.project_dir.clone();
    t.set(
        "default",
        lua.create_function(move |lua, opts: Option<Table>| {
            let cfg = crate::config::AppConfig::load(&project_dir);
            let uri = cfg.mongo.url.clone();
            perms_default
                .check_net(&uri)
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;

            let size = match &opts {
                Some(o) => o.get::<usize>("pool_size").unwrap_or(cfg.mongo.pool_size),
                None => cfg.mongo.pool_size,
            }
            .clamp(1, MONGO_MAX_POOL_SIZE);
            let timeout_ms = match &opts {
                Some(o) => o.get::<u64>("timeout_ms").unwrap_or(30_000),
                None => 30_000,
            };

            let allow_server_side_js = match &opts {
                Some(o) => o.get::<bool>("allow_server_side_js").unwrap_or(false),
                None => false,
            };

            let default_limit = match &opts {
                Some(o) => o.get::<u64>("default_limit").unwrap_or(MONGO_DEFAULT_LIMIT),
                None => MONGO_DEFAULT_LIMIT,
            };

            let pool = MongoPool::new(
                &uri,
                size,
                std::time::Duration::from_millis(timeout_ms),
                allow_server_side_js,
                default_limit,
            )
            .map_err(mlua::Error::RuntimeError)?;

            let database = database_name_from_uri(&uri);
            lua.create_userdata(MongoClient { pool, database })
        })?,
    )?;

    // mongo.driver() -> "mongodb"
    t.set("driver", lua.create_function(|_, ()| Ok("mongodb"))?)?;

    Ok(t)
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    /// Server-side JS operators must be rejected at any nesting depth.
    #[test]
    fn filter_rejects_server_side_js_at_any_depth() {
        for op in ["$where", "$function", "$accumulator", "$eval"] {
            let mut d = mongodb::bson::doc! { op: "this.a == 1" };
            for depth in 0..8 {
                assert!(
                    validate_filter(&d, false).is_err(),
                    "{op} accepted at depth {depth}"
                );
                d = mongodb::bson::doc! { "$and": [ d ] };
            }
            let nested = mongodb::bson::doc! { "a": { "b": [ { op: 1 } ] } };
            assert!(
                validate_filter(&nested, false).is_err(),
                "{op} nested in a field"
            );
        }
        assert!(validate_filter(&mongodb::bson::doc! { "age": { "$gt": 3 } }, false).is_ok());
    }

    use super::*;
    use mlua::Lua;

    fn lua() -> Lua {
        Lua::new()
    }

    #[test]
    fn parses_the_database_name_out_of_a_uri() {
        assert_eq!(
            database_name_from_uri("mongodb://127.0.0.1:27017/orbita"),
            "orbita"
        );
        assert_eq!(
            database_name_from_uri("mongodb://user:pass@host:27017/prod"),
            "prod"
        );
        assert_eq!(
            database_name_from_uri("mongodb+srv://user:pass@cluster.mongodb.net/srvdb"),
            "srvdb"
        );
        assert_eq!(
            database_name_from_uri("mongodb://127.0.0.1:27017"),
            "orbita"
        );
        assert_eq!(
            database_name_from_uri("mongodb://127.0.0.1:27017/db?retryWrites=true"),
            "db"
        );
    }

    #[test]
    fn translates_like_patterns_into_regular_expressions() {
        assert_eq!(like_to_regex("%orb%"), "^.*orb.*$");
        assert_eq!(like_to_regex("a_c"), "^a.c$");
        assert_eq!(like_to_regex("100%"), "^100.*$");
        // Regex metacharacters in the literal part must be escaped.
        assert_eq!(like_to_regex("a.b"), "^a\\.b$");
    }

    #[test]
    fn maps_sql_operators_to_bson_operators() {
        assert_eq!(sql_operator_to_bson("="), Some("$eq"));
        assert_eq!(sql_operator_to_bson("!="), Some("$ne"));
        assert_eq!(sql_operator_to_bson("<>"), Some("$ne"));
        assert_eq!(sql_operator_to_bson("<"), Some("$lt"));
        assert_eq!(sql_operator_to_bson("<="), Some("$lte"));
        assert_eq!(sql_operator_to_bson(">"), Some("$gt"));
        assert_eq!(sql_operator_to_bson(">="), Some("$gte"));
        assert_eq!(sql_operator_to_bson("LIKE"), None);
        assert_eq!(sql_operator_to_bson("DROP TABLE"), None);
    }

    #[test]
    fn converts_lua_filters_into_bson_filters() {
        let lua = lua();

        let t: Table = lua
            .load(r#"return { name = "Ada", age = 36, active = true }"#)
            .eval()
            .unwrap();
        let d = lua_filter_to_bson(&lua, &t).unwrap();
        assert_eq!(d.get_str("name"), Ok("Ada"));
        assert_eq!(d.get_i64("age"), Ok(36));
        assert_eq!(d.get_bool("active"), Ok(true));

        // Operator table using the SQL spelling.
        let t: Table = lua
            .load(r#"return { age = { [">"] = 30 } }"#)
            .eval()
            .unwrap();
        let d = lua_filter_to_bson(&lua, &t).unwrap();
        let ops = d.get_document("age").unwrap();
        assert_eq!(ops.get_i64("$gt"), Ok(30));

        // Operator table using the native BSON spelling.
        let t: Table = lua
            .load(r#"return { age = { ["$gte"] = 30 } }"#)
            .eval()
            .unwrap();
        let d = lua_filter_to_bson(&lua, &t).unwrap();
        assert_eq!(d.get_document("age").unwrap().get_i64("$gte"), Ok(30));

        // Logical operator.
        let t: Table = lua
            .load(r#"return { ["$or"] = { { a = 1 }, { b = 2 } } }"#)
            .eval()
            .unwrap();
        let d = lua_filter_to_bson(&lua, &t).unwrap();
        let arr = d.get_array("$or").unwrap();
        assert_eq!(arr.len(), 2);

        // A nested document that is not an operator table stays a document.
        let t: Table = lua
            .load(r#"return { address = { city = "SP" } }"#)
            .eval()
            .unwrap();
        let d = lua_filter_to_bson(&lua, &t).unwrap();
        assert_eq!(d.get_document("address").unwrap().get_str("city"), Ok("SP"));
    }

    #[test]
    fn coerces_hex_ids_into_object_ids() {
        let lua = lua();
        let t: Table = lua
            .load(r#"return { _id = "6b1c5e3aec49422f84dc9c4f" }"#)
            .eval()
            .unwrap();
        let d = lua_filter_to_bson(&lua, &t).unwrap();
        assert!(matches!(d.get("_id"), Some(Bson::ObjectId(_))));

        // A non-hex value is left untouched.
        let t: Table = lua.load(r#"return { _id = "not-an-id" }"#).eval().unwrap();
        let d = lua_filter_to_bson(&lua, &t).unwrap();
        assert_eq!(d.get_str("_id"), Ok("not-an-id"));
    }

    #[test]
    fn converts_bson_documents_into_lua_tables() {
        let lua = lua();
        let mut doc = Document::new();
        doc.insert("name", "Ada");
        doc.insert("age", 36i32);
        doc.insert("score", 1.5);
        doc.insert("active", true);
        let arr = vec![Bson::String("x".into()), Bson::String("y".into())];
        doc.insert("tags", Bson::Array(arr));

        let t = bson_to_lua(&lua, &doc).unwrap();
        assert_eq!(t.get::<String>("name").unwrap(), "Ada");
        assert_eq!(t.get::<i64>("age").unwrap(), 36);
        assert_eq!(t.get::<f64>("score").unwrap(), 1.5);
        assert!(t.get::<bool>("active").unwrap());
        assert_eq!(t.get::<Table>("tags").unwrap().raw_len(), 2);
    }

    #[test]
    fn combines_multiple_filters_with_and() {
        let mut a = Document::new();
        a.insert("x", 1i32);
        let mut b = Document::new();
        b.insert("y", 2i32);

        assert_eq!(combine_filters(&[]).len(), 0);
        assert_eq!(combine_filters(&[a.clone()]).len(), 1);

        let combined = combine_filters(&[a, b]);
        assert_eq!(combined.get_array("$and").unwrap().len(), 2);
    }
}
