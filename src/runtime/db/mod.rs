use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use mlua::{
    AnyUserData, Function, Lua, MultiValue, Result as LuaResult, Table, UserData, UserDataMethods,
    Value,
};
#[cfg(feature = "mysql")]
use mysql::prelude::Queryable;
use rusqlite::{Connection, types::Value as SqlValue};

use crate::runtime::stdlib::RuntimeContext;

mod access;
mod collect;
mod conn;
mod convert;
mod delete;
mod dialect;
mod my_async;
mod orm_async;
#[cfg(feature = "postgres")]
mod pg;
mod pg_async;
#[cfg(feature = "postgres")]
mod pg_coerce;
#[cfg(feature = "postgres")]
mod pg_pipeline;
#[cfg(feature = "postgres")]
pub mod pg_tls;
mod query;
mod schema;
#[cfg(any(feature = "postgres", feature = "mysql"))]
mod sql_text;
mod table;
#[cfg(test)]
mod tests;
mod update;
mod validate;
pub use validate::fuzz_ident;

pub use collect::{CollectedColumn, CollectedTable, collected_tables, set_collect_mode};
use conn::*;
pub(crate) use convert::lua_table_to_sql_params;
use convert::*;
use delete::*;
pub use dialect::*;
#[cfg(feature = "mysql")]
use my_async::*;
#[cfg(feature = "postgres")]
pub(crate) use pg::*;
use pg_async::*;
#[cfg(feature = "postgres")]
use pg_pipeline::*;
use query::*;
use schema::*;
pub use schema::{ModelColumn, create_table_sql, on_delete_sql};
use table::*;
use update::*;
use validate::*;

pub(crate) use access::{
    SqlAccess, after_transaction, default_access, in_default_transaction, open_access,
};

// ============================================================================
// Module entrypoint: `require("ob:db")`
// ============================================================================

pub fn build_db_module(lua: &Lua, ctx: RuntimeContext) -> LuaResult<Table> {
    let t = lua.create_table()?;
    let perms = ctx.permissions.clone();

    // db.default(): the connection shared by the whole app (and by `ob:queue`), read from
    // `config.toml` ([database].path) or $ORBITA_DB / $DATABASE_URL.
    let perms_def = ctx.permissions.clone();
    let proj_dir_def = ctx.project_dir.clone();
    t.set(
        "default",
        lua.create_function(move |lua, ()| {
            let db = access::default_orb_db_for(lua, &proj_dir_def, &perms_def)?;
            lua.create_userdata(db)
        })?,
    )?;

    t.set(
        "connect",
        lua.create_function(move |lua, path: Option<String>| {
            let target = path.unwrap_or_else(|| ":memory:".to_string());
            let db = open_orb_db(&target, &perms)?;
            lua.create_userdata(db)
        })?,
    )?;

    // Column type constructors (Kotlin Exposed style)
    for (fn_name, sql_type) in [
        ("integer", "INTEGER"),
        ("text", "TEXT"),
        ("real", "REAL"),
        ("boolean", "INTEGER"),
        ("datetime", "TEXT"),
        ("blob", "BLOB"),
    ] {
        t.set(
            fn_name,
            lua.create_function(move |lua, ()| lua.create_userdata(ColumnBuilder::new(sql_type)))?,
        )?;
    }

    Ok(t)
}
