use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use mlua::{
    AnyUserData, Function, Lua, LuaSerdeExt, MultiValue, RegistryKey, Result as LuaResult, Table,
    UserData, UserDataMethods, Value,
};

use crate::runtime::prepare_source;
use crate::runtime::stdlib::{RuntimeContext, render_compiled_template, render_vnode};

mod cookies;
mod ctx;
mod dispatch;
mod errors;
mod files;
mod forms;
mod health;
mod inspect;
#[cfg(test)]
mod load_only_tests;
#[cfg(test)]
mod locale_tests;
mod middleware;
mod module;
mod partial;
#[cfg(test)]
mod partial_tests;
mod problem;
mod render;
mod response;
mod state;
mod static_files;
#[cfg(test)]
mod tests;
mod trie;
mod upload;
#[cfg(test)]
mod upload_tests;
mod validation;
#[cfg(test)]
mod validation_tests;

use cookies::*;
use ctx::*;
use files::*;
use forms::*;
use problem::*;
use response::*;
use state::*;
use trie::*;
use validation::*;

pub use forms::{fuzz_multipart, url_decode};
pub use inspect::{
    RouteInfo, collect_routes, dump_mode, format_table, format_table_styled, set_dump_mode,
};
pub use module::build_router_module;
pub(crate) use response::format_sse_item;

/// `route_load_fn` for the regression tests outside this module.
#[cfg(test)]
pub(crate) fn route_load_fn_for_tests(tbl: &mlua::Table) -> mlua::Result<Option<mlua::Function>> {
    render::route_load_fn(tbl)
}
