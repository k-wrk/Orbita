use super::*;

// ============================================================================
// PostgreSQL driver thread
// ============================================================================
//
// The `postgres` crate's synchronous API drives its own tokio runtime: every
// method (`execute`, `query`, `query_one`, ...) funnels into
// `Connection::block_on`, which calls `Runtime::block_on` on that private
// runtime. Calling it from a thread that is already inside another runtime
// aborts the process with:
//
//   > Cannot start a runtime from within a runtime.
//
// Orbita's runtime *is* a tokio runtime (`#[tokio::main]` in `main.rs`, plus
// hyper for the HTTP server), so every PostgreSQL statement issued from Lua
// would panic. We therefore run the whole PostgreSQL pool on a dedicated OS
// thread that is *not* inside any runtime, and hand work to it over a
// channel. The same approach is used by `ob:mongo`.

pub(super) type PgParams = Vec<SqlValue>;

/// Number of PostgreSQL connections in the pool when the URL and the environment do not say.
pub(super) const PG_POOL_SIZE: usize = 16;

/// The most connections one pool may open.
pub(super) const PG_POOL_MAX: usize = 64;

/// Takes the pool size out of a connection URL (`?pool=8`, or `pool_size=8`) and returns the URL without
/// it, since the server's driver does not know the parameter. Without the parameter the size comes from
/// `ORBITA_DB_POOL`, then from `PG_POOL_SIZE`. A size outside 1..=64 is clamped.
pub(super) fn split_pool_size(target: &str) -> (String, usize) {
    let from_env = std::env::var("ORBITA_DB_POOL")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok());
    let Some((base, query)) = target.split_once('?') else {
        return (
            target.to_string(),
            from_env.unwrap_or(PG_POOL_SIZE).clamp(1, PG_POOL_MAX),
        );
    };
    let mut size = None;
    let kept: Vec<&str> = query
        .split('&')
        .filter(|kv| {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            if k == "pool" || k == "pool_size" {
                size = v.parse::<usize>().ok();
                false
            } else {
                true
            }
        })
        .collect();
    let url = if kept.is_empty() {
        base.to_string()
    } else {
        format!("{base}?{}", kept.join("&"))
    };
    (
        url,
        size.or(from_env)
            .unwrap_or(PG_POOL_SIZE)
            .clamp(1, PG_POOL_MAX),
    )
}

/// How long a caller waits for the driver thread to answer.
pub(super) const PG_QUERY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// Server-side statement timeout, so a runaway query is cancelled by
/// PostgreSQL instead of holding a driver thread forever.
pub(super) const PG_STATEMENT_TIMEOUT_MS: u64 = 30_000;

/// Where the connection's thread sends the answer: to a caller that blocks on a channel, or to one that
/// awaits, so a request handler can let other requests run while the database works.
pub(super) enum PgReply<T> {
    Blocking(std::sync::mpsc::Sender<Result<T, String>>),
    Awaiting(tokio::sync::oneshot::Sender<Result<T, String>>),
}

impl<T> PgReply<T> {
    pub(super) fn send(self, value: Result<T, String>) {
        match self {
            PgReply::Blocking(tx) => {
                let _ = tx.send(value);
            }
            PgReply::Awaiting(tx) => {
                let _ = tx.send(value);
            }
        }
    }
}

impl<T> From<std::sync::mpsc::Sender<Result<T, String>>> for PgReply<T> {
    fn from(tx: std::sync::mpsc::Sender<Result<T, String>>) -> Self {
        PgReply::Blocking(tx)
    }
}

pub(super) enum PgCmd {
    Execute {
        sql: String,
        params: PgParams,
        reply: PgReply<u64>,
    },
    Query {
        sql: String,
        params: PgParams,
        reply: PgReply<Vec<postgres::Row>>,
    },
    QueryOne {
        sql: String,
        params: PgParams,
        reply: PgReply<Option<postgres::Row>>,
    },
    /// Several statements in one round trip; the answers come back in the order of the statements.
    Batch {
        items: Vec<(String, PgParams)>,
        reply: PgReply<Vec<BatchOut>>,
    },
    /// Checks that the connection is alive; used to validate a new pool.
    Ping {
        reply: PgReply<()>,
    },
    Shutdown,
}

/// One PostgreSQL connection, driven by its own OS thread.
///
/// A thread per connection (rather than one thread for the whole pool) is what
/// keeps the pool concurrent: a slow query occupies only its own connection
/// and never blocks the others.
pub(super) struct PgConn {
    pub(super) tx: std::sync::mpsc::Sender<PgCmd>,
    pub(super) join: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl PgConn {
    pub(super) fn spawn(
        target: &str,
        index: usize,
        connect_error: Arc<Mutex<Option<String>>>,
    ) -> Result<Self, String> {
        let (tx, rx) = std::sync::mpsc::channel::<PgCmd>();
        let target = target.to_string();
        let join = std::thread::Builder::new()
            .name(format!("orbita-postgres-{index}"))
            .spawn(move || pg_driver_loop(target, rx, connect_error))
            .map_err(|e| format!("ob:db postgres spawn driver thread: {e}"))?;
        Ok(Self {
            tx,
            join: Mutex::new(Some(join)),
        })
    }
}

impl Drop for PgConn {
    fn drop(&mut self) {
        let _ = self.tx.send(PgCmd::Shutdown);
        if let Some(h) = self.join.lock().unwrap().take() {
            let _ = h.join();
        }
    }
}

/// The PostgreSQL pool: N connections, each on its own thread, plus a
/// round-robin selector.
pub(super) struct PgDriver {
    pub(super) conns: Vec<PgConn>,
    pub(super) rr: AtomicUsize,
    pub(super) timeout: std::time::Duration,
    pub(super) connect_error: Arc<Mutex<Option<String>>>,
}

impl PgDriver {
    pub(super) fn spawn(target: &str, size: usize) -> Result<Self, String> {
        let connect_error = Arc::new(Mutex::new(None));
        let mut conns = Vec::with_capacity(size);
        for i in 0..size {
            conns.push(PgConn::spawn(target, i, connect_error.clone())?);
        }
        let driver = Self {
            conns,
            rr: AtomicUsize::new(0),
            timeout: PG_QUERY_TIMEOUT,
            connect_error,
        };

        // Validate the connection eagerly. The driver threads connect in the
        // background, so without this a bad host, port, password or TLS mode
        // would only surface on the first query — and the real reason would be
        // buried in stderr.
        driver.ping()?;

        Ok(driver)
    }

    /// Checks that the pool can serve a statement, failing with the real
    /// connection error when it cannot.
    pub(super) fn ping(&self) -> Result<(), String> {
        let (reply_tx, reply_rx) = std::sync::mpsc::channel();
        let slot = self.slot(false);
        if self
            .conns
            .get(slot)
            .ok_or_else(|| "ob:db postgres: no connection available".to_string())?
            .tx
            .send(PgCmd::Ping {
                reply: reply_tx.into(),
            })
            .is_err()
        {
            return Err(self.connect_reason());
        }
        match reply_rx.recv_timeout(self.timeout) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => Err(e),
            Err(_) => Err(self.connect_reason()),
        }
    }

    /// The reason the driver thread could not connect, if known.
    pub(super) fn connect_reason(&self) -> String {
        self.connect_error
            .lock()
            .ok()
            .and_then(|slot| slot.clone())
            .unwrap_or_else(|| {
                "ob:db postgres: could not reach the server — check the host, port, credentials and sslmode"
                    .to_string()
            })
    }

    /// Picks the connection for a statement. During a transaction every
    /// statement must land on the same connection, so slot 0 is used.
    pub(super) fn slot(&self, in_tx: bool) -> usize {
        if in_tx || self.conns.is_empty() {
            return 0;
        }
        self.rr.fetch_add(1, Ordering::Relaxed) % self.conns.len()
    }

    pub(super) fn send(&self, slot: usize, cmd: PgCmd) -> Result<(), String> {
        self.conns
            .get(slot)
            .ok_or_else(|| "ob:db postgres: no connection available".to_string())?
            .tx
            .send(cmd)
            .map_err(|_| "ob:db connection is closed".to_string())
    }

    /// Waits for a reply without holding the thread: the caller is a coroutine that yields until the
    /// connection's thread answers, and other requests run meanwhile.
    pub(super) async fn wait_async<T>(
        &self,
        rx: tokio::sync::oneshot::Receiver<Result<T, String>>,
    ) -> Result<T, String> {
        let closed = || "ob:db postgres: the connection closed before it answered".to_string();
        if tokio::runtime::Handle::try_current().is_ok() {
            match tokio::time::timeout(self.timeout, rx).await {
                Ok(Ok(r)) => r,
                Ok(Err(_)) => Err(closed()),
                Err(_) => Err(format!(
                    "ob:db postgres: request failed: timed out waiting on database response after {:?}",
                    self.timeout
                )),
            }
        } else {
            rx.await.map_err(|_| closed())?
        }
    }

    /// Waits for a reply, giving up after the configured timeout so a wedged
    /// driver thread cannot hang the caller forever.
    pub(super) fn wait<T>(
        &self,
        rx: std::sync::mpsc::Receiver<Result<T, String>>,
    ) -> Result<T, String> {
        rx.recv_timeout(self.timeout)
            .map_err(|e| format!("ob:db postgres: request failed: {e}"))?
    }
}

/// Formats a `postgres::Error` with its full source chain.
///
/// The crate's own `Display` is terse ("db error", "error connecting to
/// server"); the useful detail — the SQLSTATE, the message from the server —
/// lives in the error's `source`.
pub(super) fn describe_pg_error(err: &postgres::Error) -> String {
    let mut out = err.to_string();
    let mut source = std::error::Error::source(err);
    while let Some(cause) = source {
        let text = cause.to_string();
        if !text.is_empty() && !out.contains(&text) {
            out.push_str(": ");
            out.push_str(&text);
        }
        source = cause.source();
    }
    out
}

/// The message of a PostgreSQL error. The driver's `Display` for a server error is just "db error";
/// the reason (`relation "x" does not exist`, `duplicate key value ...`) is in the details.
pub(crate) fn pg_error_text(e: &postgres::Error) -> String {
    match e.as_db_error() {
        Some(db) => format!("{} (SQLSTATE {})", db.message(), db.code().code()),
        None => e.to_string(),
    }
}

/// The plain mapping of one value, for parameter types `pg_coerce` does not convert.
pub(super) fn pg_param_box(v: &SqlValue) -> Box<dyn postgres::types::ToSql + Sync> {
    match v {
        SqlValue::Null => Box::new(Option::<String>::None),
        SqlValue::Integer(n) => Box::new(*n),
        SqlValue::Real(f) => Box::new(*f),
        SqlValue::Text(s) => Box::new(s.clone()),
        SqlValue::Blob(b) => Box::new(b.clone()),
    }
}

pub(super) fn pg_row_value_to_lua(lua: &Lua, row: &postgres::Row, idx: usize) -> LuaResult<Value> {
    use postgres::types::Type;
    let col_type = row.columns()[idx].type_();
    let val = match *col_type {
        Type::BOOL => match row.try_get::<_, Option<bool>>(idx) {
            Ok(Some(b)) => Value::Boolean(b),
            Ok(None) => Value::Nil,
            Err(_) => Value::Nil,
        },
        Type::INT2 => match row.try_get::<_, Option<i16>>(idx) {
            Ok(Some(n)) => Value::Integer(n as i32),
            _ => Value::Nil,
        },
        Type::INT4 => match row.try_get::<_, Option<i32>>(idx) {
            Ok(Some(n)) => Value::Integer(n),
            _ => Value::Nil,
        },
        Type::INT8 => match row.try_get::<_, Option<i64>>(idx) {
            Ok(Some(n)) => {
                if let Ok(i32_v) = i32::try_from(n) {
                    Value::Integer(i32_v)
                } else {
                    Value::Number(n as f64)
                }
            }
            _ => Value::Nil,
        },
        Type::FLOAT4 => match row.try_get::<_, Option<f32>>(idx) {
            Ok(Some(f)) => Value::Number(f as f64),
            _ => Value::Nil,
        },
        Type::FLOAT8 => match row.try_get::<_, Option<f64>>(idx) {
            Ok(Some(f)) => Value::Number(f),
            _ => Value::Nil,
        },
        Type::BYTEA => match row.try_get::<_, Option<Vec<u8>>>(idx) {
            Ok(Some(b)) => Value::String(lua.create_string(&b)?),
            _ => Value::Nil,
        },
        ref t if super::sql_text::TextColumn::handles(t) => {
            match row.try_get::<_, Option<super::sql_text::TextColumn>>(idx) {
                Ok(Some(c)) => Value::String(lua.create_string(&c.0)?),
                _ => Value::Nil,
            }
        }
        _ => match row.try_get::<_, Option<String>>(idx) {
            Ok(Some(s)) => Value::String(lua.create_string(&s)?),
            _ => Value::Nil,
        },
    };
    Ok(val)
}

#[cfg(test)]
mod pool_tests {
    use super::*;

    #[test]
    fn the_pool_size_leaves_the_url_and_is_clamped() {
        let (url, n) = split_pool_size("postgres://u:p@h:5432/d?pool=8&sslmode=disable");
        assert_eq!(
            (url.as_str(), n),
            ("postgres://u:p@h:5432/d?sslmode=disable", 8)
        );
        let (url, n) = split_pool_size("postgres://u:p@h/d?pool_size=500");
        assert_eq!((url.as_str(), n), ("postgres://u:p@h/d", PG_POOL_MAX));
        let (_, n) = split_pool_size("postgres://u:p@h/d?pool=0");
        assert_eq!(n, 1);
    }

    #[test]
    fn a_url_without_the_parameter_is_untouched() {
        let (url, _) = split_pool_size("postgres://u:p@h/d?sslmode=require");
        assert_eq!(url, "postgres://u:p@h/d?sslmode=require");
    }
}
