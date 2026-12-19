use super::*;

mod cors;
mod csrf;
mod locale;
mod metrics;
mod rate_limit;
#[cfg(feature = "redis")]
mod redis_pool;
mod security_headers;
mod signed_urls;

pub(super) fn register_all(lua: &Lua, t: &Table) -> LuaResult<()> {
    csrf::register(lua, t)?;
    security_headers::register(lua, t)?;
    signed_urls::register(lua, t)?;
    metrics::register(lua, t)?;
    rate_limit::register(lua, t)?;
    cors::register(lua, t)?;
    locale::register(lua, t)?;
    Ok(())
}
