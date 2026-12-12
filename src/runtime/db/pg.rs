use super::*;

/// Rewrites SQLite/MySQL `?` placeholders into PostgreSQL `$1, $2, ...`
/// while ignoring `?` inside single or double-quoted string literals.
pub fn rewrite_pg_placeholders(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len() + 16);
    let mut chars = sql.chars().peekable();
    let mut in_quote: Option<char> = None;
    let mut idx = 1usize;
    // Set while inside a `--` line comment or a `/* */` block comment.
    let mut in_line_comment = false;
    let mut in_block_comment = false;
    // The tag of a dollar-quoted string (`$$…$$` or `$tag$…$tag$`), if any.
    let mut dollar_tag: Option<String> = None;

    while let Some(ch) = chars.next() {
        // --- comments -------------------------------------------------
        if in_line_comment {
            out.push(ch);
            if ch == '\n' {
                in_line_comment = false;
            }
            continue;
        }
        if in_block_comment {
            out.push(ch);
            if ch == '*' && chars.peek() == Some(&'/') {
                out.push(chars.next().unwrap());
                in_block_comment = false;
            }
            continue;
        }

        // --- dollar-quoted strings ------------------------------------
        if dollar_tag.is_some() {
            out.push(ch);
            if ch == '$' {
                // The opening `$` was already consumed; the rest of the
                // closing delimiter must match `tag`.
                let tag = dollar_tag.take().unwrap_or_default();
                let mut candidate = String::new();
                for c in chars.by_ref() {
                    candidate.push(c);
                    if candidate.len() == tag.len() {
                        break;
                    }
                }
                out.push_str(&candidate);
                if candidate != tag {
                    // Not the closing delimiter after all — keep reading.
                    dollar_tag = Some(tag);
                }
            }
            continue;
        }

        // --- quoted strings -------------------------------------------
        if let Some(q) = in_quote {
            out.push(ch);
            if ch == q {
                if chars.peek() == Some(&q) {
                    out.push(chars.next().unwrap());
                } else {
                    in_quote = None;
                }
            }
            continue;
        }

        match ch {
            '\'' | '"' => {
                in_quote = Some(ch);
                out.push(ch);
            }
            '-' if chars.peek() == Some(&'-') => {
                out.push(ch);
                out.push(chars.next().unwrap());
                in_line_comment = true;
            }
            '/' if chars.peek() == Some(&'*') => {
                out.push(ch);
                out.push(chars.next().unwrap());
                in_block_comment = true;
            }
            '$' => {
                // A dollar-quoted string starts with `$$` or `$tag$`.
                let mut delim = String::from("$");
                for c in chars.by_ref() {
                    delim.push(c);
                    if c == '$' {
                        break;
                    }
                    if !c.is_ascii_alphanumeric() && c != '_' {
                        // Not a dollar quote: emit what we consumed and carry on.
                        break;
                    }
                }
                out.push_str(&delim);
                if delim.len() >= 2 && delim.ends_with('$') {
                    // Store the delimiter without its leading `$`, so that the
                    // closing delimiter can be matched against what follows
                    // the `$` we consume when closing.
                    dollar_tag = Some(delim[1..].to_string());
                }
            }
            '?' => {
                out.push('$');
                out.push_str(&idx.to_string());
                idx += 1;
            }
            _ => out.push(ch),
        }
    }
    out
}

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

/// Number of PostgreSQL connections in the pool.
pub(super) const PG_POOL_SIZE: usize = 4;

/// How long a caller waits for the driver thread to answer.
pub(super) const PG_QUERY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// Server-side statement timeout, so a runaway query is cancelled by
/// PostgreSQL instead of holding a driver thread forever.
pub(super) const PG_STATEMENT_TIMEOUT_MS: u64 = 30_000;

pub(super) enum PgCmd {
    Execute {
        sql: String,
        params: PgParams,
        reply: std::sync::mpsc::Sender<Result<u64, String>>,
    },
    Query {
        sql: String,
        params: PgParams,
        reply: std::sync::mpsc::Sender<Result<Vec<postgres::Row>, String>>,
    },
    QueryOne {
        sql: String,
        params: PgParams,
        reply: std::sync::mpsc::Sender<Result<Option<postgres::Row>, String>>,
    },
    /// Checks that the connection is alive; used to validate a new pool.
    Ping {
        reply: std::sync::mpsc::Sender<Result<(), String>>,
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
            .send(PgCmd::Ping { reply: reply_tx })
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

/// Connects to PostgreSQL, honouring the `sslmode` parameter of the URL.
///
/// * `disable` — plaintext (the historical behaviour of this driver).
/// * `prefer`  — try TLS, fall back to plaintext when the server refuses it.
/// * `require` / `verify-ca` / `verify-full` — TLS is mandatory; the
///   connection fails rather than silently downgrading to plaintext.
pub(super) fn connect_postgres(target: &str) -> Result<postgres::Client, String> {
    use crate::runtime::db::pg_tls::SslMode;

    let mode = SslMode::from_url(target);
    // The `postgres` crate only understands `disable|prefer|require`; the
    // stricter modes are enforced by the connector, so they are passed down as
    // `require` (TLS mandatory).
    let url = crate::runtime::db::pg_tls::rewrite_sslmode(target, mode);

    if !mode.is_encrypted() {
        return postgres::Client::connect(&url, postgres::NoTls)
            .map_err(|e| format!("ob:db postgres connect (no TLS): {}", describe_pg_error(&e)));
    }

    match mode {
        SslMode::Prefer => {
            let tls = crate::runtime::db::pg_tls::RustlsConnect::new(mode)
                .map_err(|e| format!("ob:db postgres connect: {e}"))?;
            match postgres::Client::connect(&url, tls) {
                Ok(client) => Ok(client),
                Err(tls_err) => {
                    // A pool opens several connections: say it once per process, not once each.
                    static TLS_FALLBACK_WARNED: std::sync::Once = std::sync::Once::new();
                    TLS_FALLBACK_WARNED.call_once(|| {
                        eprintln!(
                            "ob:db postgres: TLS connection failed ({tls_err}); retrying without TLS. \
                             The credentials and the data will travel unencrypted. \
                             Add `sslmode=disable` to the URL to silence this on a trusted network."
                        );
                    });
                    let plain =
                        crate::runtime::db::pg_tls::rewrite_sslmode(target, SslMode::Disable);
                    postgres::Client::connect(&plain, postgres::NoTls).map_err(|e| {
                        format!("ob:db postgres connect (no TLS): {}", describe_pg_error(&e))
                    })
                }
            }
        }
        _ => {
            let tls = crate::runtime::db::pg_tls::RustlsConnect::new(mode)
                .map_err(|e| format!("ob:db postgres connect: {e}"))?;
            postgres::Client::connect(&url, tls).map_err(|e| {
                format!(
                    "ob:db postgres connect (TLS required): {}",
                    describe_pg_error(&e)
                )
            })
        }
    }
}

pub(super) fn pg_driver_loop(
    target: String,
    rx: std::sync::mpsc::Receiver<PgCmd>,
    connect_error: Arc<Mutex<Option<String>>>,
) {
    // This thread is intentionally NOT inside a tokio runtime: the `postgres`
    // crate needs the calling thread to be runtime-free so its internal
    // `block_on` calls are legal.
    let mut client = match connect_postgres(&target) {
        Ok(c) => c,
        Err(e) => {
            // Keep the reason so the caller can report it instead of only
            // writing it to stderr.
            if let Ok(mut slot) = connect_error.lock() {
                *slot = Some(e.clone());
            }
            eprintln!("ob:db postgres connect failed: {e}");
            return;
        }
    };

    // Bound how long a single statement may run, so a runaway query is
    // cancelled by the server instead of wedging this thread.
    let _ = client.execute(
        &format!("SET statement_timeout = {PG_STATEMENT_TIMEOUT_MS}"),
        &[],
    );

    while let Ok(cmd) = rx.recv() {
        match cmd {
            PgCmd::Execute { sql, params, reply } => {
                let r = prepare_and_bind(&mut client, &sql, &params).and_then(|(stmt, boxed)| {
                    let refs: Vec<&(dyn postgres::types::ToSql + Sync)> =
                        boxed.iter().map(|b| b.as_ref()).collect();
                    client.execute(&stmt, &refs).map_err(|e| pg_error_text(&e))
                });
                let _ = reply.send(r);
            }
            PgCmd::Query { sql, params, reply } => {
                let r = prepare_and_bind(&mut client, &sql, &params).and_then(|(stmt, boxed)| {
                    let refs: Vec<&(dyn postgres::types::ToSql + Sync)> =
                        boxed.iter().map(|b| b.as_ref()).collect();
                    client.query(&stmt, &refs).map_err(|e| pg_error_text(&e))
                });
                let _ = reply.send(r);
            }
            PgCmd::QueryOne { sql, params, reply } => {
                let r = prepare_and_bind(&mut client, &sql, &params).and_then(|(stmt, boxed)| {
                    let refs: Vec<&(dyn postgres::types::ToSql + Sync)> =
                        boxed.iter().map(|b| b.as_ref()).collect();
                    client
                        .query_opt(&stmt, &refs)
                        .map_err(|e| pg_error_text(&e))
                });
                let _ = reply.send(r);
            }
            PgCmd::Ping { reply } => {
                let _ = reply.send(Ok(()));
            }
            PgCmd::Shutdown => break,
        }
    }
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
fn pg_param_box(v: &SqlValue) -> Box<dyn postgres::types::ToSql + Sync> {
    match v {
        SqlValue::Null => Box::new(Option::<String>::None),
        SqlValue::Integer(n) => Box::new(*n),
        SqlValue::Real(f) => Box::new(*f),
        SqlValue::Text(s) => Box::new(s.clone()),
        SqlValue::Blob(b) => Box::new(b.clone()),
    }
}

/// Prepares `sql` and converts `params` to the types the server reports for it.
fn prepare_and_bind(
    client: &mut postgres::Client,
    sql: &str,
    params: &[SqlValue],
) -> Result<
    (
        postgres::Statement,
        Vec<Box<dyn postgres::types::ToSql + Sync>>,
    ),
    String,
> {
    let stmt = client.prepare(sql).map_err(|e| pg_error_text(&e))?;
    let boxed = super::pg_coerce::bind(stmt.params(), params, pg_param_box)?;
    Ok((stmt, boxed))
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
