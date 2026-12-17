use super::*;

mod client;
mod conn_errors;
mod server;
mod sse;
pub(crate) mod tls;
mod workers;
mod ws;

use server::*;
use sse::*;
use ws::*;

pub(super) fn build_http_module(lua: &Lua, ctx: RuntimeContext) -> LuaResult<Table> {
    let t = lua.create_table()?;

    client::register(lua, &ctx, &t)?;
    server::register(lua, &ctx, &t)?;

    Ok(t)
}
