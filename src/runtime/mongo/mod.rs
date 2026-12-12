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

mod bson_lua;
mod client;
mod collection;
mod delete;
mod driver;
mod filter;
mod pool;
mod query;
#[cfg(test)]
mod tests;
mod update;
mod validate;
pub use validate::fuzz_filter;

use bson_lua::*;
use client::*;
use collection::*;
use delete::*;
use driver::*;
use filter::*;
use pool::*;
use query::*;
use update::*;
use validate::*;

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
