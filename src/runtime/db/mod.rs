use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use mlua::{
    AnyUserData, Function, Lua, MultiValue, Result as LuaResult, Table, UserData, UserDataMethods,
    Value,
};
use mysql::prelude::Queryable;
use rusqlite::{Connection, types::Value as SqlValue};

use crate::runtime::stdlib::RuntimeContext;

mod collect;
mod conn;
mod convert;
mod delete;
mod dialect;
mod pg;
mod pg_coerce;
pub mod pg_tls;
mod query;
mod schema;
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
pub use pg::*;
use query::*;
use schema::*;
pub use schema::{ModelColumn, create_table_sql};
use table::*;
use update::*;
use validate::*;

// ============================================================================
// Module entrypoint: `require("ob:db")`
// ============================================================================

pub fn build_db_module(lua: &Lua, ctx: RuntimeContext) -> LuaResult<Table> {
    let t = lua.create_table()?;
    let perms = ctx.permissions.clone();
    let default_slot: Arc<Mutex<Option<OrbDb>>> = Arc::new(Mutex::new(None));

    // db.default() — singleton compartilhado lido de `config.toml` ([database].path) ou $ORBITA_DB
    let perms_def = ctx.permissions.clone();
    let proj_dir_def = ctx.project_dir.clone();
    let slot_def = default_slot.clone();
    t.set(
        "default",
        lua.create_function(move |lua, ()| {
            {
                let guard = slot_def.lock().unwrap();
                if let Some(ref existing) = *guard {
                    return lua.create_userdata(existing.clone());
                }
            }
            let cfg = crate::config::AppConfig::load(&proj_dir_def);
            let target = cfg.database.path;
            let db = open_orb_db(&target, &perms_def)?;
            let probe = db.clone();
            crate::runtime::health::register("database", move || probe.ping());
            *slot_def.lock().unwrap() = Some(db.clone());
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
