//! `/_orbita/health` (liveness) and `/_orbita/ready` (readiness), served before user routes so
//! every app answers Kubernetes-style probes with no code.

use super::*;
use crate::runtime::health;

pub(super) const LIVE_PATH: &str = "/_orbita/health";
pub(super) const READY_PATH: &str = "/_orbita/ready";

fn wants_verbose(req: &Table) -> bool {
    req.get::<Table>("query")
        .ok()
        .and_then(|q| q.get::<Value>("verbose").ok())
        .is_some_and(|v| match v {
            Value::String(s) => matches!(s.to_str().as_deref(), Ok("1") | Ok("true")),
            Value::Integer(n) => n == 1,
            Value::Boolean(b) => b,
            _ => false,
        })
}

fn no_store(resp: Value) -> LuaResult<Value> {
    if let Value::Table(ref t) = resp
        && let Ok(h) = t.get::<Table>("headers")
    {
        h.set("Cache-Control", "no-store")?;
    }
    Ok(resp)
}

impl OrbRouter {
    /// The response for a health path, or `None` when `path` is not one.
    pub(super) fn builtin_health(
        &self,
        lua: &Lua,
        req: &Table,
        path: &str,
    ) -> LuaResult<Option<Value>> {
        if path != LIVE_PATH && path != READY_PATH {
            return Ok(None);
        }
        let verbose = wants_verbose(req);
        let body = lua.create_table()?;

        if path == LIVE_PATH {
            body.set("status", "ok")?;
            if verbose {
                body.set("version", env!("CARGO_PKG_VERSION"))?;
            }
            return Ok(Some(no_store(build_json_response(
                lua,
                Value::Table(body),
                200,
            )?)?));
        }

        let checks = health::check_all();
        let ready = checks.iter().all(|c| c.up);
        body.set("status", if ready { "ready" } else { "unavailable" })?;
        if verbose {
            let map = lua.create_table()?;
            for c in &checks {
                let entry = lua.create_table()?;
                entry.set("status", if c.up { "up" } else { "down" })?;
                if let Some(info) = &c.info {
                    entry.set("driver", info.as_str())?;
                }
                // Error text can name hosts and paths: show it outside production only.
                if let Some(err) = &c.error
                    && !self.is_prod()
                {
                    entry.set("error", err.as_str())?;
                }
                map.set(c.name.as_str(), entry)?;
            }
            body.set("checks", map)?;
        }
        let status = if ready { 200 } else { 503 };
        Ok(Some(no_store(build_json_response(
            lua,
            Value::Table(body),
            status,
        )?)?))
    }
}
