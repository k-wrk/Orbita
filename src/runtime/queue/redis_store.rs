//! The locks and counters of the `redis` driver, also usable alone as `[queue] store = "redis"`
//! for a driver that has none of its own (SQS, RabbitMQ).

use std::sync::{Arc, Mutex};

use mlua::{Lua, Result as LuaResult};

use super::driver::Store;
use super::job::now_ms;
use super::redis_driver::{Conn, rt, with};

pub struct RedisStore {
    pub(super) conn: Conn,
    pub(super) prefix: String,
}

impl RedisStore {
    /// Only the locks and counters, for a driver that has none of its own (SQS).
    pub fn open(url: &str, prefix: &str) -> LuaResult<Arc<Self>> {
        let client = redis::Client::open(url).map_err(|e| rt("connect", e))?;
        Ok(Arc::new(Self {
            conn: Arc::new(Mutex::new(
                client.get_connection().map_err(|e| rt("connect", e))?,
            )),
            prefix: if prefix.is_empty() { "orbita" } else { prefix }.to_string(),
        }))
    }
}

impl Store for RedisStore {
    fn acquire(&self, _lua: &Lua, key: &str, ttl_secs: u64) -> LuaResult<bool> {
        let reply: Option<String> = with(&self.conn, "SET NX", |c| {
            redis::cmd("SET")
                .arg(format!("{}:lock:{key}", self.prefix))
                .arg(1)
                .arg("NX")
                .arg("PX")
                .arg(ttl_secs.saturating_mul(1000).max(1))
                .query(c)
        })?;
        Ok(reply.is_some())
    }

    fn release(&self, _lua: &Lua, key: &str) -> LuaResult<()> {
        with(&self.conn, "DEL", |c| {
            redis::cmd("DEL")
                .arg(format!("{}:lock:{key}", self.prefix))
                .query::<i64>(c)
        })?;
        Ok(())
    }

    fn add(&self, _lua: &Lua, key: &str, delta: i64, ttl_secs: u64) -> LuaResult<i64> {
        let name = format!("{}:counter:{key}", self.prefix);
        // One round trip: the new value, and the expiry renewed.
        let (n, _): (i64, i64) = with(&self.conn, "INCRBY", |c| {
            let ttl = ttl_secs.max(1);
            redis::pipe()
                .atomic()
                .cmd("INCRBY")
                .arg(&name)
                .arg(delta)
                .cmd("EXPIRE")
                .arg(&name)
                .arg(ttl)
                .query(c)
        })?;
        Ok(n)
    }

    fn get(&self, _lua: &Lua, key: &str) -> LuaResult<i64> {
        let n: Option<i64> = with(&self.conn, "GET", |c| {
            redis::cmd("GET")
                .arg(format!("{}:counter:{key}", self.prefix))
                .query(c)
        })?;
        Ok(n.unwrap_or(0))
    }

    fn hit(&self, _lua: &Lua, key: &str, window_secs: u64) -> LuaResult<i64> {
        let window = window_secs.max(1) as i64 * 1000;
        let slot = format!("{}:hit:{key}#{}", self.prefix, now_ms() / window);
        let n: i64 = with(&self.conn, "INCR", |c| {
            redis::cmd("INCR").arg(&slot).query(c)
        })?;
        if n == 1 {
            with(&self.conn, "PEXPIRE", |c| {
                redis::cmd("PEXPIRE")
                    .arg(&slot)
                    .arg(window * 2)
                    .query::<i64>(c)
            })?;
        }
        Ok(n)
    }
}
