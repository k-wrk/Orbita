use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use argon2::{
    Argon2,
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
};
use bytes::Bytes;
use flate2::{Compression, write::GzEncoder};
use futures_util::{SinkExt, StreamExt};
use http_body_util::{BodyExt, Limited};
use hyper::body::Incoming;
use hyper::header::{HeaderName, HeaderValue};
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as AutoServerBuilder;
use hyper_util::server::graceful::GracefulShutdown;
use mlua::{
    Function, Lua, LuaSerdeExt, MultiValue, Result as LuaResult, Table, UserData, UserDataMethods,
    Value,
};
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;

use crate::permissions::Permissions;

mod config;
mod crypto;
mod embed;
mod env;
mod fs;
mod html;
pub(crate) mod http;
mod json;
mod path;
mod process;
mod sqlite;
mod template;

use config::*;
pub(crate) use crypto::generate_random_bytes;
use crypto::*;
use embed::*;
use env::*;
use fs::*;
pub use html::*;
use http::*;
use json::*;
use path::*;
use process::*;
use sqlite::*;
pub use template::*;

/// Context shared by the native `orb:*`.
#[derive(Clone)]
pub struct RuntimeContext {
    pub project_dir: PathBuf,
    pub permissions: Arc<Permissions>,
    pub embedded_files: Option<Arc<HashMap<String, Vec<u8>>>>,
    pub script_args: Arc<Vec<String>>,
}

/// Builds a native `ob:<name>` module on demand.
pub fn load_builtin_module(
    lua: &Lua,
    name: &str,
    ctx: &RuntimeContext,
) -> LuaResult<Option<Table>> {
    let module = match name {
        "ob:fs" => build_fs_module(lua, ctx.clone())?,
        "ob:json" => build_json_module(lua)?,
        "ob:env" => build_env_module(lua, ctx.clone())?,
        "ob:http" => build_http_module(lua, ctx.clone())?,
        "ob:router" => crate::runtime::router::build_router_module(lua, ctx.clone())?,
        "ob:sqlite" => build_sqlite_module(lua, ctx.clone())?,
        "ob:db" => crate::runtime::db::build_db_module(lua, ctx.clone())?,
        #[cfg(feature = "mongo")]
        "ob:mongo" => crate::runtime::mongo::build_mongo_module(lua, ctx.clone())?,
        #[cfg(not(feature = "mongo"))]
        "ob:mongo" => {
            return Err(mlua::Error::RuntimeError(
                "ob:mongo requires the 'mongo' feature (rebuild with --features mongo)".into(),
            ));
        }
        "ob:embed" => build_embed_module(lua, ctx.clone())?,
        "ob:html" => build_html_module(lua, ctx.clone())?,
        "ob:crypto" => build_crypto_module(lua)?,
        "ob:path" => build_path_module(lua)?,
        "ob:process" => build_process_module(lua, ctx.clone())?,
        "ob:config" => build_config_module(lua, ctx.clone())?,
        "ob:cache" => crate::runtime::cache::build_cache_module(lua, &ctx.project_dir)?,
        "ob:log" => crate::runtime::observability::build_log_module(lua, ctx.project_dir.clone())?,
        "ob:queue" => crate::runtime::queue::build_queue_module(lua, ctx.clone())?,
        "ob:cron" => crate::runtime::jobs::build_cron_module(lua)?,
        "ob:context" => crate::runtime::context::build_context_module(lua)?,
        "ob:feature" => crate::runtime::feature::build_feature_module(lua, ctx.clone())?,
        "ob:workflow" => crate::runtime::workflow::build_workflow_module(lua, ctx.clone())?,
        "ob:storage" => crate::runtime::storage::build_storage_module(lua, ctx.clone())?,
        "ob:mail" => crate::runtime::mail::build_mail_module(lua, ctx.clone())?,
        "ob:broadcast" => crate::runtime::broadcast::build_broadcast_module(lua)?,
        "ob:auth" => crate::runtime::auth::build_auth_module(lua)?,
        "ob:time" => crate::runtime::time::build_time_module(lua, ctx.clone())?,
        "ob:i18n" => crate::runtime::i18n::build_i18n_module(lua, ctx.clone())?,
        "ob:cli" => crate::runtime::cli_mod::build_cli_module(lua, ctx.clone())?,
        "ob:admin" => crate::runtime::admin::build_admin_module(lua, ctx)?,
        _ => return Ok(None),
    };
    Ok(Some(module))
}
