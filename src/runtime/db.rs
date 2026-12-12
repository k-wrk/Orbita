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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DbDialect {
    Sqlite,
    Postgres,
    Mysql,
}

impl DbDialect {
    pub fn from_target(target: &str) -> Self {
        let lower = target.trim().to_ascii_lowercase();
        if lower.starts_with("postgres://") || lower.starts_with("postgresql://") {
            Self::Postgres
        } else if lower.starts_with("mysql://") {
            Self::Mysql
        } else {
            Self::Sqlite
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Sqlite => "sqlite",
            Self::Postgres => "postgres",
            Self::Mysql => "mysql",
        }
    }
}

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
// Column definition builder (Kotlin Exposed style)
// ============================================================================

#[derive(Debug, Clone)]
struct ColumnSpec {
    sql_type: String,
    primary_key: bool,
    auto_increment: bool,
    not_null: bool,
    unique: bool,
    default_sql: Option<String>,
    references: Option<(String, String)>,
}

impl ColumnSpec {
    fn new(sql_type: &str) -> Self {
        Self {
            sql_type: sql_type.to_string(),
            primary_key: false,
            auto_increment: false,
            not_null: false,
            unique: false,
            default_sql: None,
            references: None,
        }
    }

    fn to_ddl_for(&self, name: &str, dialect: DbDialect) -> String {
        let mut parts = vec![name.to_string()];

        match dialect {
            DbDialect::Sqlite => {
                parts.push(self.sql_type.clone());
                if self.primary_key {
                    parts.push("PRIMARY KEY".to_string());
                }
                if self.auto_increment {
                    parts.push("AUTOINCREMENT".to_string());
                }
            }
            DbDialect::Postgres => {
                if self.primary_key && self.auto_increment {
                    parts.push("BIGSERIAL PRIMARY KEY".to_string());
                } else {
                    let pg_type = match self.sql_type.as_str() {
                        "REAL" => "DOUBLE PRECISION",
                        "BLOB" => "BYTEA",
                        other => other,
                    };
                    parts.push(pg_type.to_string());
                    if self.primary_key {
                        parts.push("PRIMARY KEY".to_string());
                    }
                }
            }
            DbDialect::Mysql => {
                let my_type = match self.sql_type.as_str() {
                    "INTEGER" => "BIGINT",
                    "TEXT" if self.unique || self.primary_key => "VARCHAR(255)",
                    "REAL" => "DOUBLE",
                    other => other,
                };
                parts.push(my_type.to_string());
                if self.primary_key {
                    parts.push("PRIMARY KEY".to_string());
                }
                if self.auto_increment {
                    parts.push("AUTO_INCREMENT".to_string());
                }
            }
        }

        if self.not_null {
            parts.push("NOT NULL".to_string());
        }
        if self.unique {
            parts.push("UNIQUE".to_string());
        }
        if let Some(ref def) = self.default_sql {
            let norm_def = if dialect != DbDialect::Sqlite && def == "(datetime('now'))" {
                "CURRENT_TIMESTAMP"
            } else {
                def.as_str()
            };
            parts.push(format!("DEFAULT {norm_def}"));
        }
        if let Some((ref r_tbl, ref r_col)) = self.references {
            parts.push(format!("REFERENCES {r_tbl}({r_col})"));
        }
        parts.join(" ")
    }
}

#[derive(Clone)]
struct ColumnBuilder {
    spec: Arc<Mutex<ColumnSpec>>,
}

impl ColumnBuilder {
    fn new(sql_type: &str) -> Self {
        Self {
            spec: Arc::new(Mutex::new(ColumnSpec::new(sql_type))),
        }
    }

    fn snapshot(&self) -> ColumnSpec {
        self.spec.lock().unwrap().clone()
    }
}

impl UserData for ColumnBuilder {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_function("primary_key", |_, ud: AnyUserData| {
            ud.borrow::<ColumnBuilder>()?
                .spec
                .lock()
                .unwrap()
                .primary_key = true;
            Ok(ud)
        });
        methods.add_function("auto_increment", |_, ud: AnyUserData| {
            ud.borrow::<ColumnBuilder>()?
                .spec
                .lock()
                .unwrap()
                .auto_increment = true;
            Ok(ud)
        });
        methods.add_function("not_null", |_, ud: AnyUserData| {
            ud.borrow::<ColumnBuilder>()?.spec.lock().unwrap().not_null = true;
            Ok(ud)
        });
        methods.add_function("unique", |_, ud: AnyUserData| {
            ud.borrow::<ColumnBuilder>()?.spec.lock().unwrap().unique = true;
            Ok(ud)
        });
        methods.add_function("default_now", |_, ud: AnyUserData| {
            ud.borrow::<ColumnBuilder>()?
                .spec
                .lock()
                .unwrap()
                .default_sql = Some("(datetime('now'))".to_string());
            Ok(ud)
        });
        methods.add_function("default", |_, (ud, val): (AnyUserData, Value)| {
            // A column default is embedded as a SQL literal, so only scalar
            // values are accepted. Any other type used to be rendered with
            // its Lua debug representation (`table: 0x7f...`), producing a
            // literal that is at best meaningless and at worst an injection
            // vector.
            let sql = match val {
                Value::Integer(n) => n.to_string(),
                Value::Number(f) => f.to_string(),
                Value::Boolean(b) => if b { "1" } else { "0" }.to_string(),
                Value::String(s) => {
                    let escaped = s.to_str()?.replace('\'', "''");
                    format!("'{escaped}'")
                }
                Value::Nil => "NULL".to_string(),
                other => {
                    return Err(mlua::Error::RuntimeError(format!(
                        "ob:db default() accepts a string, number, boolean or nil (got {other:?})"
                    )));
                }
            };
            ud.borrow::<ColumnBuilder>()?
                .spec
                .lock()
                .unwrap()
                .default_sql = Some(sql);
            Ok(ud)
        });
        methods.add_function(
            "references",
            |_, (ud, table, col): (AnyUserData, String, String)| {
                validate_ident(&table)?;
                validate_ident(&col)?;
                ud.borrow::<ColumnBuilder>()?
                    .spec
                    .lock()
                    .unwrap()
                    .references = Some((table, col));
                Ok(ud)
            },
        );
    }
}

// ============================================================================
// Database connection (OrbDb — SQLite, PostgreSQL, MySQL)
// ============================================================================

enum DbBackend {
    Sqlite {
        conn: Arc<Mutex<Option<Connection>>>,
        readers: Arc<Vec<Mutex<Connection>>>,
        reader_idx: Arc<AtomicUsize>,
    },
    Postgres {
        driver: Arc<PgDriver>,
    },
    Mysql {
        pool: Arc<Mutex<Option<mysql::Pool>>>,
        tx_conn: Arc<Mutex<Option<mysql::PooledConn>>>,
    },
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

type PgParams = Vec<SqlValue>;

/// Number of PostgreSQL connections in the pool.
const PG_POOL_SIZE: usize = 4;

/// How long a caller waits for the driver thread to answer.
const PG_QUERY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// Server-side statement timeout, so a runaway query is cancelled by
/// PostgreSQL instead of holding a driver thread forever.
const PG_STATEMENT_TIMEOUT_MS: u64 = 30_000;

enum PgCmd {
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
struct PgConn {
    tx: std::sync::mpsc::Sender<PgCmd>,
    join: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl PgConn {
    fn spawn(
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
struct PgDriver {
    conns: Vec<PgConn>,
    rr: AtomicUsize,
    timeout: std::time::Duration,
    connect_error: Arc<Mutex<Option<String>>>,
}

impl PgDriver {
    fn spawn(target: &str, size: usize) -> Result<Self, String> {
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
    fn ping(&self) -> Result<(), String> {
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
    fn connect_reason(&self) -> String {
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
    fn slot(&self, in_tx: bool) -> usize {
        if in_tx || self.conns.is_empty() {
            return 0;
        }
        self.rr.fetch_add(1, Ordering::Relaxed) % self.conns.len()
    }

    fn send(&self, slot: usize, cmd: PgCmd) -> Result<(), String> {
        self.conns
            .get(slot)
            .ok_or_else(|| "ob:db postgres: no connection available".to_string())?
            .tx
            .send(cmd)
            .map_err(|_| "ob:db connection is closed".to_string())
    }

    /// Waits for a reply, giving up after the configured timeout so a wedged
    /// driver thread cannot hang the caller forever.
    fn wait<T>(&self, rx: std::sync::mpsc::Receiver<Result<T, String>>) -> Result<T, String> {
        rx.recv_timeout(self.timeout)
            .map_err(|e| format!("ob:db postgres: request failed: {e}"))?
    }
}

/// Formats a `postgres::Error` with its full source chain.
///
/// The crate's own `Display` is terse ("db error", "error connecting to
/// server"); the useful detail — the SQLSTATE, the message from the server —
/// lives in the error's `source`.
fn describe_pg_error(err: &postgres::Error) -> String {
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
fn connect_postgres(target: &str) -> Result<postgres::Client, String> {
    use crate::runtime::pg_tls::SslMode;

    let mode = SslMode::from_url(target);
    // The `postgres` crate only understands `disable|prefer|require`; the
    // stricter modes are enforced by the connector, so they are passed down as
    // `require` (TLS mandatory).
    let url = crate::runtime::pg_tls::rewrite_sslmode(target, mode);

    if !mode.is_encrypted() {
        return postgres::Client::connect(&url, postgres::NoTls)
            .map_err(|e| format!("ob:db postgres connect (no TLS): {}", describe_pg_error(&e)));
    }

    match mode {
        SslMode::Prefer => {
            let tls = crate::runtime::pg_tls::RustlsConnect::new(mode)
                .map_err(|e| format!("ob:db postgres connect: {e}"))?;
            match postgres::Client::connect(&url, tls) {
                Ok(client) => Ok(client),
                Err(tls_err) => {
                    eprintln!(
                        "ob:db postgres: TLS connection failed ({tls_err}); retrying without TLS. \
                         The credentials and the data will travel unencrypted."
                    );
                    let plain = crate::runtime::pg_tls::rewrite_sslmode(target, SslMode::Disable);
                    postgres::Client::connect(&plain, postgres::NoTls).map_err(|e| {
                        format!("ob:db postgres connect (no TLS): {}", describe_pg_error(&e))
                    })
                }
            }
        }
        _ => {
            let tls = crate::runtime::pg_tls::RustlsConnect::new(mode)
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

fn pg_driver_loop(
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
                let boxed = pg_params_box(&params);
                let refs: Vec<&(dyn postgres::types::ToSql + Sync)> =
                    boxed.iter().map(|b| b.as_ref()).collect();
                let r = client
                    .execute(sql.as_str(), &refs)
                    .map_err(|e| e.to_string());
                let _ = reply.send(r);
            }
            PgCmd::Query { sql, params, reply } => {
                let boxed = pg_params_box(&params);
                let refs: Vec<&(dyn postgres::types::ToSql + Sync)> =
                    boxed.iter().map(|b| b.as_ref()).collect();
                let r = client.query(sql.as_str(), &refs).map_err(|e| e.to_string());
                let _ = reply.send(r);
            }
            PgCmd::QueryOne { sql, params, reply } => {
                let boxed = pg_params_box(&params);
                let refs: Vec<&(dyn postgres::types::ToSql + Sync)> =
                    boxed.iter().map(|b| b.as_ref()).collect();
                let r = client
                    .query_opt(sql.as_str(), &refs)
                    .map_err(|e| e.to_string());
                let _ = reply.send(r);
            }
            PgCmd::Ping { reply } => {
                let _ = reply.send(Ok(()));
            }
            PgCmd::Shutdown => break,
        }
    }
}

#[derive(Clone)]
struct OrbDb {
    backend: Arc<DbBackend>,
    dialect: DbDialect,
    in_tx: Arc<AtomicBool>,
}

fn db_open_with_pool(target: &str, conn: Connection) -> OrbDb {
    let mut readers = Vec::new();
    if target != ":memory:" {
        let _ = conn.execute_batch(
            "PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA busy_timeout = 5000; PRAGMA cache_size = -16000; PRAGMA temp_store = MEMORY;",
        );
        let p = Path::new(target);
        for _ in 0..4 {
            if let Ok(rconn) = Connection::open_with_flags(
                p,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
                    | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
            ) {
                let _ = rconn.execute_batch(
                    "PRAGMA busy_timeout = 5000; PRAGMA cache_size = -16000; PRAGMA temp_store = MEMORY;",
                );
                readers.push(Mutex::new(rconn));
            }
        }
    } else {
        let _ = conn.execute_batch("PRAGMA foreign_keys = ON;");
    }

    OrbDb {
        backend: Arc::new(DbBackend::Sqlite {
            conn: Arc::new(Mutex::new(Some(conn))),
            readers: Arc::new(readers),
            reader_idx: Arc::new(AtomicUsize::new(0)),
        }),
        dialect: DbDialect::Sqlite,
        in_tx: Arc::new(AtomicBool::new(false)),
    }
}

fn open_orb_db(target: &str, perms: &crate::permissions::Permissions) -> LuaResult<OrbDb> {
    // MongoDB is a document store, not a SQL engine: it has no `exec`/`query`,
    // no `CREATE TABLE` and no `.sql` migrations. It lives in its own module
    // (`ob:mongo`) instead of being forced into this SQL layer.
    let lower = target.trim().to_ascii_lowercase();
    if lower.starts_with("mongodb://") || lower.starts_with("mongodb+srv://") {
        return Err(mlua::Error::RuntimeError(format!(
            "ob:db does not support MongoDB. Use require(\"ob:mongo\").connect(\"{target}\") instead."
        )));
    }

    match DbDialect::from_target(target) {
        DbDialect::Postgres => {
            perms
                .check_net(target)
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            let driver = PgDriver::spawn(target, PG_POOL_SIZE)
                .map_err(|e| mlua::Error::RuntimeError(format!("ob:db postgres connect: {e}")))?;
            Ok(OrbDb {
                backend: Arc::new(DbBackend::Postgres {
                    driver: Arc::new(driver),
                }),
                dialect: DbDialect::Postgres,
                in_tx: Arc::new(AtomicBool::new(false)),
            })
        }
        DbDialect::Mysql => {
            perms
                .check_net(target)
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            let pool = mysql::Pool::new(target)
                .map_err(|e| mlua::Error::RuntimeError(format!("ob:db mysql connect: {e}")))?;
            Ok(OrbDb {
                backend: Arc::new(DbBackend::Mysql {
                    pool: Arc::new(Mutex::new(Some(pool))),
                    tx_conn: Arc::new(Mutex::new(None)),
                }),
                dialect: DbDialect::Mysql,
                in_tx: Arc::new(AtomicBool::new(false)),
            })
        }
        DbDialect::Sqlite => {
            let conn = if target == ":memory:" {
                Connection::open_in_memory()
            } else {
                let p = Path::new(target);
                perms
                    .check_read(p)
                    .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                perms
                    .check_write(p)
                    .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                if let Some(parent) = p.parent()
                    && !parent.as_os_str().is_empty()
                {
                    let _ = std::fs::create_dir_all(parent);
                }
                Connection::open(p)
            }
            .map_err(|e| mlua::Error::RuntimeError(format!("ob:db sqlite('{target}'): {e}")))?;
            Ok(db_open_with_pool(target, conn))
        }
    }
}

fn db_query_uses_writer(sql: &str) -> bool {
    let trimmed = sql.trim_start();
    let upper: String = trimmed
        .chars()
        .take(16)
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if upper.starts_with("PRAGMA")
        || upper.starts_with("INSERT")
        || upper.starts_with("UPDATE")
        || upper.starts_with("DELETE")
        || upper.starts_with("CREATE")
        || upper.starts_with("DROP")
        || upper.starts_with("ALTER")
        || upper.starts_with("BEGIN")
        || upper.starts_with("COMMIT")
        || upper.starts_with("ROLLBACK")
    {
        return true;
    }
    let lower = sql.to_ascii_lowercase();
    lower.contains("last_insert_rowid") || lower.contains("changes()")
}

fn run_db_cached_query(
    lua: &Lua,
    conn: &Connection,
    sql: &str,
    params: &[SqlValue],
) -> LuaResult<Table> {
    let mut stmt = conn
        .prepare_cached(sql)
        .map_err(|e| mlua::Error::RuntimeError(format!("ob:db prepare: {e} (SQL: {sql})")))?;
    let col_count = stmt.column_count();
    let mut col_keys: Vec<mlua::String> = Vec::with_capacity(col_count);
    for i in 0..col_count {
        let name = stmt.column_name(i).unwrap_or("");
        col_keys.push(lua.create_string(name)?);
    }

    let mut rows = stmt
        .query(rusqlite::params_from_iter(params.iter()))
        .map_err(|e| mlua::Error::RuntimeError(format!("ob:db query: {e}")))?;

    let result = lua.create_table()?;
    let mut idx = 1usize;
    while let Some(row) = rows
        .next()
        .map_err(|e| mlua::Error::RuntimeError(format!("ob:db row: {e}")))?
    {
        let row_tbl = lua.create_table_with_capacity(0, col_count)?;
        for (i, col_key) in col_keys.iter().enumerate() {
            let val = row
                .get_ref(i)
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            let lua_val = match val {
                rusqlite::types::ValueRef::Null => Value::Nil,
                rusqlite::types::ValueRef::Integer(n) => {
                    if let Ok(i32_val) = i32::try_from(n) {
                        Value::Integer(i32_val)
                    } else {
                        Value::Number(n as f64)
                    }
                }
                rusqlite::types::ValueRef::Real(f) => Value::Number(f),
                rusqlite::types::ValueRef::Text(b) => Value::String(lua.create_string(b)?),
                rusqlite::types::ValueRef::Blob(b) => Value::String(lua.create_string(b)?),
            };
            row_tbl.raw_set(col_key.clone(), lua_val)?;
        }
        result.raw_set(idx, row_tbl)?;
        idx += 1;
    }
    Ok(result)
}

fn sql_value_to_mysql(v: &SqlValue) -> mysql::Value {
    match v {
        SqlValue::Null => mysql::Value::NULL,
        SqlValue::Integer(n) => mysql::Value::Int(*n),
        SqlValue::Real(f) => mysql::Value::Double(*f),
        SqlValue::Text(s) => mysql::Value::Bytes(s.as_bytes().to_vec()),
        SqlValue::Blob(b) => mysql::Value::Bytes(b.clone()),
    }
}

fn pg_params_box(params: &[SqlValue]) -> Vec<Box<dyn postgres::types::ToSql + Sync>> {
    params
        .iter()
        .map(|v| -> Box<dyn postgres::types::ToSql + Sync> {
            match v {
                SqlValue::Null => Box::new(Option::<String>::None),
                SqlValue::Integer(n) => Box::new(*n),
                SqlValue::Real(f) => Box::new(*f),
                SqlValue::Text(s) => Box::new(s.clone()),
                SqlValue::Blob(b) => Box::new(b.clone()),
            }
        })
        .collect()
}

fn pg_row_value_to_lua(lua: &Lua, row: &postgres::Row, idx: usize) -> LuaResult<Value> {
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
        _ => match row.try_get::<_, Option<String>>(idx) {
            Ok(Some(s)) => Value::String(lua.create_string(&s)?),
            _ => Value::Nil,
        },
    };
    Ok(val)
}

fn mysql_val_to_lua(lua: &Lua, val: mysql::Value) -> LuaResult<Value> {
    Ok(match val {
        mysql::Value::NULL => Value::Nil,
        mysql::Value::Int(n) => {
            if let Ok(i32_v) = i32::try_from(n) {
                Value::Integer(i32_v)
            } else {
                Value::Number(n as f64)
            }
        }
        mysql::Value::UInt(n) => {
            if let Ok(i32_v) = i32::try_from(n) {
                Value::Integer(i32_v)
            } else {
                Value::Number(n as f64)
            }
        }
        mysql::Value::Float(f) => Value::Number(f as f64),
        mysql::Value::Double(f) => Value::Number(f),
        mysql::Value::Bytes(b) => Value::String(lua.create_string(&b)?),
        other => Value::String(lua.create_string(format!("{other:?}"))?),
    })
}

impl OrbDb {
    fn exec_sql(&self, sql: &str, params: &[SqlValue]) -> LuaResult<usize> {
        match self.backend.as_ref() {
            DbBackend::Sqlite { conn, .. } => {
                let guard = conn
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("ob:db lock poisoned".into()))?;
                let c = guard.as_ref().ok_or_else(|| {
                    mlua::Error::RuntimeError("ob:db connection is closed".into())
                })?;
                let mut stmt = c.prepare_cached(sql).map_err(|e| {
                    mlua::Error::RuntimeError(format!("ob:db exec: {e} (SQL: {sql})"))
                })?;
                stmt.execute(rusqlite::params_from_iter(params.iter()))
                    .map_err(|e| mlua::Error::RuntimeError(format!("ob:db exec: {e} (SQL: {sql})")))
            }
            DbBackend::Postgres { driver } => {
                let pg_sql = rewrite_pg_placeholders(sql);
                let in_tx = self.in_tx.load(Ordering::Relaxed);
                let slot = driver.slot(in_tx);
                let (reply_tx, reply_rx) = std::sync::mpsc::channel();
                driver
                    .send(
                        slot,
                        PgCmd::Execute {
                            sql: pg_sql.clone(),
                            params: params.to_vec(),
                            reply: reply_tx,
                        },
                    )
                    .map_err(mlua::Error::RuntimeError)?;
                let n = driver
                    .wait(reply_rx)
                    .map_err(mlua::Error::RuntimeError)
                    .map_err(|e| {
                        mlua::Error::RuntimeError(format!(
                            "ob:db postgres exec: {e} (SQL: {pg_sql})"
                        ))
                    })?;
                Ok(n as usize)
            }
            DbBackend::Mysql { pool, tx_conn } => {
                let my_params: Vec<mysql::Value> = params.iter().map(sql_value_to_mysql).collect();
                if self.in_tx.load(Ordering::Relaxed) {
                    let mut tx_guard = tx_conn.lock().map_err(|_| {
                        mlua::Error::RuntimeError("ob:db mysql tx lock poisoned".into())
                    })?;
                    if let Some(ref mut c) = *tx_guard {
                        c.exec_drop(sql, mysql::Params::Positional(my_params))
                            .map_err(|e| {
                                mlua::Error::RuntimeError(format!(
                                    "ob:db mysql exec: {e} (SQL: {sql})"
                                ))
                            })?;
                        return Ok(c.affected_rows() as usize);
                    }
                }
                let pool_guard = pool
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("ob:db mysql lock poisoned".into()))?;
                let p = pool_guard.as_ref().ok_or_else(|| {
                    mlua::Error::RuntimeError("ob:db connection is closed".into())
                })?;
                let mut c = p
                    .get_conn()
                    .map_err(|e| mlua::Error::RuntimeError(format!("ob:db mysql get_conn: {e}")))?;
                c.exec_drop(sql, mysql::Params::Positional(my_params))
                    .map_err(|e| {
                        mlua::Error::RuntimeError(format!("ob:db mysql exec: {e} (SQL: {sql})"))
                    })?;
                Ok(c.affected_rows() as usize)
            }
        }
    }

    fn exec_insert_id(&self, sql: &str, params: &[SqlValue], pk_col: &str) -> LuaResult<i64> {
        match self.backend.as_ref() {
            DbBackend::Sqlite { conn, .. } => {
                let guard = conn
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("ob:db lock poisoned".into()))?;
                let c = guard.as_ref().ok_or_else(|| {
                    mlua::Error::RuntimeError("ob:db connection is closed".into())
                })?;
                let mut stmt = c.prepare_cached(sql).map_err(|e| {
                    mlua::Error::RuntimeError(format!("ob:db insert: {e} (SQL: {sql})"))
                })?;
                stmt.execute(rusqlite::params_from_iter(params.iter()))
                    .map_err(|e| {
                        mlua::Error::RuntimeError(format!("ob:db insert: {e} (SQL: {sql})"))
                    })?;
                Ok(c.last_insert_rowid())
            }
            DbBackend::Postgres { driver } => {
                let pg_sql = format!("{} RETURNING {pk_col}", rewrite_pg_placeholders(sql));
                let in_tx = self.in_tx.load(Ordering::Relaxed);
                let slot = driver.slot(in_tx);
                let (reply_tx, reply_rx) = std::sync::mpsc::channel();
                driver
                    .send(
                        slot,
                        PgCmd::QueryOne {
                            sql: pg_sql.clone(),
                            params: params.to_vec(),
                            reply: reply_tx,
                        },
                    )
                    .map_err(mlua::Error::RuntimeError)?;
                let row = driver
                    .wait(reply_rx)
                    .map_err(mlua::Error::RuntimeError)
                    .map_err(|e| {
                        mlua::Error::RuntimeError(format!(
                            "ob:db postgres insert: {e} (SQL: {pg_sql})"
                        ))
                    })?;
                let Some(row) = row else {
                    return Ok(0);
                };
                if let Ok(id) = row.try_get::<_, i64>(0) {
                    Ok(id)
                } else if let Ok(id) = row.try_get::<_, i32>(0) {
                    Ok(id as i64)
                } else {
                    Ok(0)
                }
            }
            DbBackend::Mysql { pool, tx_conn } => {
                let my_params: Vec<mysql::Value> = params.iter().map(sql_value_to_mysql).collect();
                if self.in_tx.load(Ordering::Relaxed) {
                    let mut tx_guard = tx_conn.lock().map_err(|_| {
                        mlua::Error::RuntimeError("ob:db mysql tx lock poisoned".into())
                    })?;
                    if let Some(ref mut c) = *tx_guard {
                        c.exec_drop(sql, mysql::Params::Positional(my_params))
                            .map_err(|e| {
                                mlua::Error::RuntimeError(format!("ob:db mysql insert: {e}"))
                            })?;
                        return Ok(c.last_insert_id() as i64);
                    }
                }
                let pool_guard = pool
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("ob:db mysql lock poisoned".into()))?;
                let p = pool_guard.as_ref().ok_or_else(|| {
                    mlua::Error::RuntimeError("ob:db connection is closed".into())
                })?;
                let mut c = p
                    .get_conn()
                    .map_err(|e| mlua::Error::RuntimeError(format!("ob:db mysql get_conn: {e}")))?;
                c.exec_drop(sql, mysql::Params::Positional(my_params))
                    .map_err(|e| mlua::Error::RuntimeError(format!("ob:db mysql insert: {e}")))?;
                Ok(c.last_insert_id() as i64)
            }
        }
    }

    fn query_rows(&self, lua: &Lua, sql: &str, params: &[SqlValue]) -> LuaResult<Table> {
        match self.backend.as_ref() {
            DbBackend::Sqlite {
                conn,
                readers,
                reader_idx,
            } => {
                if !readers.is_empty()
                    && !self.in_tx.load(Ordering::Relaxed)
                    && !db_query_uses_writer(sql)
                {
                    let idx = reader_idx.fetch_add(1, Ordering::Relaxed) % readers.len();
                    let guard = readers[idx].lock().map_err(|_| {
                        mlua::Error::RuntimeError("ob:db reader lock poisoned".into())
                    })?;
                    return run_db_cached_query(lua, &guard, sql, params);
                }
                let guard = conn
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("ob:db lock poisoned".into()))?;
                let c = guard.as_ref().ok_or_else(|| {
                    mlua::Error::RuntimeError("ob:db connection is closed".into())
                })?;
                run_db_cached_query(lua, c, sql, params)
            }
            DbBackend::Postgres { driver } => {
                let pg_sql = rewrite_pg_placeholders(sql);
                let in_tx = self.in_tx.load(Ordering::Relaxed);
                let slot = driver.slot(in_tx);
                let (reply_tx, reply_rx) = std::sync::mpsc::channel();
                driver
                    .send(
                        slot,
                        PgCmd::Query {
                            sql: pg_sql.clone(),
                            params: params.to_vec(),
                            reply: reply_tx,
                        },
                    )
                    .map_err(mlua::Error::RuntimeError)?;
                let rows = driver
                    .wait(reply_rx)
                    .map_err(mlua::Error::RuntimeError)
                    .map_err(|e| {
                        mlua::Error::RuntimeError(format!(
                            "ob:db postgres query: {e} (SQL: {pg_sql})"
                        ))
                    })?;
                let result = lua.create_table()?;
                for (row_idx, row) in rows.iter().enumerate() {
                    let cols = row.columns();
                    let row_tbl = lua.create_table_with_capacity(0, cols.len())?;
                    for (ci, col) in cols.iter().enumerate() {
                        let v = pg_row_value_to_lua(lua, row, ci)?;
                        row_tbl.raw_set(col.name(), v)?;
                    }
                    result.raw_set(row_idx + 1, row_tbl)?;
                }
                Ok(result)
            }
            DbBackend::Mysql { pool, tx_conn } => {
                let my_params: Vec<mysql::Value> = params.iter().map(sql_value_to_mysql).collect();
                let mut rows_out: Vec<mysql::Row> = if self.in_tx.load(Ordering::Relaxed) {
                    let mut tx_guard = tx_conn.lock().map_err(|_| {
                        mlua::Error::RuntimeError("ob:db mysql tx lock poisoned".into())
                    })?;
                    if let Some(ref mut c) = *tx_guard {
                        c.exec(sql, mysql::Params::Positional(my_params))
                            .map_err(|e| {
                                mlua::Error::RuntimeError(format!(
                                    "ob:db mysql query: {e} (SQL: {sql})"
                                ))
                            })?
                    } else {
                        Vec::new()
                    }
                } else {
                    let pool_guard = pool.lock().map_err(|_| {
                        mlua::Error::RuntimeError("ob:db mysql lock poisoned".into())
                    })?;
                    let p = pool_guard.as_ref().ok_or_else(|| {
                        mlua::Error::RuntimeError("ob:db connection is closed".into())
                    })?;
                    let mut c = p.get_conn().map_err(|e| {
                        mlua::Error::RuntimeError(format!("ob:db mysql get_conn: {e}"))
                    })?;
                    c.exec(sql, mysql::Params::Positional(my_params))
                        .map_err(|e| {
                            mlua::Error::RuntimeError(format!(
                                "ob:db mysql query: {e} (SQL: {sql})"
                            ))
                        })?
                };

                let result = lua.create_table()?;
                for (row_idx, row) in rows_out.drain(..).enumerate() {
                    let cols = row.columns_ref().to_vec();
                    let row_tbl = lua.create_table_with_capacity(0, cols.len())?;
                    let vals = row.unwrap();
                    for (col, val) in cols.iter().zip(vals) {
                        let name = col.name_str();
                        row_tbl.raw_set(name.as_ref(), mysql_val_to_lua(lua, val)?)?;
                    }
                    result.raw_set(row_idx + 1, row_tbl)?;
                }
                Ok(result)
            }
        }
    }

    fn begin_tx(&self) -> LuaResult<()> {
        if let DbBackend::Mysql { pool, tx_conn } = self.backend.as_ref() {
            let pool_guard = pool
                .lock()
                .map_err(|_| mlua::Error::RuntimeError("ob:db mysql lock poisoned".into()))?;
            let p = pool_guard
                .as_ref()
                .ok_or_else(|| mlua::Error::RuntimeError("ob:db connection is closed".into()))?;
            let mut c = p
                .get_conn()
                .map_err(|e| mlua::Error::RuntimeError(format!("ob:db mysql tx: {e}")))?;
            c.query_drop("START TRANSACTION")
                .map_err(|e| mlua::Error::RuntimeError(format!("ob:db mysql tx: {e}")))?;
            *tx_conn.lock().unwrap() = Some(c);
            return Ok(());
        }
        self.exec_sql("BEGIN", &[])?;
        Ok(())
    }

    fn commit_tx(&self) -> LuaResult<()> {
        if let DbBackend::Mysql { tx_conn, .. } = self.backend.as_ref() {
            if let Some(mut c) = tx_conn.lock().unwrap().take() {
                c.query_drop("COMMIT")
                    .map_err(|e| mlua::Error::RuntimeError(format!("ob:db mysql commit: {e}")))?;
            }
            return Ok(());
        }
        self.exec_sql("COMMIT", &[])?;
        Ok(())
    }

    fn rollback_tx(&self) -> LuaResult<()> {
        if let DbBackend::Mysql { tx_conn, .. } = self.backend.as_ref() {
            if let Some(mut c) = tx_conn.lock().unwrap().take() {
                let _ = c.query_drop("ROLLBACK");
            }
            return Ok(());
        }
        let _ = self.exec_sql("ROLLBACK", &[]);
        Ok(())
    }

    fn close(&self) -> LuaResult<()> {
        match self.backend.as_ref() {
            DbBackend::Sqlite { conn, .. } => {
                *conn.lock().unwrap() = None;
            }
            DbBackend::Postgres { .. } => {
                // The driver thread is stopped when the backend is dropped.
            }
            DbBackend::Mysql { pool, tx_conn } => {
                *tx_conn.lock().unwrap() = None;
                *pool.lock().unwrap() = None;
            }
        }
        Ok(())
    }
}

impl UserData for OrbDb {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        // db:table("tasks", { id = db_mod.integer():primary_key(), ... })
        methods.add_method("table", |lua, this, (name, cols_tbl): (String, Table)| {
            validate_ident(&name)?;
            let mut cols: Vec<(String, ColumnSpec)> = Vec::new();
            let mut pk_col = "id".to_string();

            for pair in cols_tbl.pairs::<String, AnyUserData>() {
                let (col_name, ud) = pair?;
                validate_ident(&col_name)?;
                let spec = ud.borrow::<ColumnBuilder>()?.snapshot();
                if spec.primary_key {
                    pk_col = col_name.clone();
                }
                cols.push((col_name, spec));
            }
            // Ordena PK primeiro, depois alfabeticamente para DDL determinístico
            cols.sort_by(|a, b| {
                b.1.primary_key
                    .cmp(&a.1.primary_key)
                    .then_with(|| a.0.cmp(&b.0))
            });

            lua.create_userdata(OrbTable {
                db: this.clone(),
                name,
                pk_col,
                columns: Arc::new(cols),
            })
        });

        // db:create_tables(Users, Tasks, ...) — estilo Exposed SchemaUtils.create(...)
        methods.add_method("create_tables", |_, this, args: MultiValue| {
            for val in args {
                if let Value::UserData(ud) = val {
                    let tbl = ud.borrow::<OrbTable>()?;
                    let ddl = tbl.build_create_sql();
                    this.exec_sql(&ddl, &[])?;
                }
            }
            Ok(())
        });

        // db:driver() -> "sqlite" | "postgres" | "mysql"
        methods.add_method("driver", |_, this, ()| Ok(this.dialect.as_str()));

        // db:transaction(function() ... end)
        methods.add_method("transaction", |_, this, func: Function| {
            this.in_tx.store(true, Ordering::Relaxed);
            let res = (|| {
                this.begin_tx()?;
                match func.call::<Value>(()) {
                    Ok(val) => {
                        this.commit_tx()?;
                        Ok(val)
                    }
                    Err(err) => {
                        let _ = this.rollback_tx();
                        Err(err)
                    }
                }
            })();
            this.in_tx.store(false, Ordering::Relaxed);
            res
        });

        // Raw SQL escape hatches
        methods.add_method("exec", |_, this, (sql, params): (String, Option<Table>)| {
            let p = lua_table_to_sql_params(params)?;
            this.exec_sql(&sql, &p)
        });

        methods.add_method(
            "query",
            |lua, this, (sql, params): (String, Option<Table>)| {
                let p = lua_table_to_sql_params(params)?;
                this.query_rows(lua, &sql, &p)
            },
        );

        methods.add_method(
            "query_one",
            |lua, this, (sql, params): (String, Option<Table>)| {
                let p = lua_table_to_sql_params(params)?;
                let rows = this.query_rows(lua, &sql, &p)?;
                if rows.raw_len() == 0 {
                    Ok(Value::Nil)
                } else {
                    rows.raw_get::<Value>(1)
                }
            },
        );

        methods.add_method("close", |_, this, ()| this.close());
    }
}

// ============================================================================
// Table (DAO + DSL entrypoints)
// ============================================================================

#[derive(Clone)]
struct OrbTable {
    db: OrbDb,
    name: String,
    pk_col: String,
    columns: Arc<Vec<(String, ColumnSpec)>>,
}

impl OrbTable {
    fn build_create_sql(&self) -> String {
        let dialect = self.db.dialect;
        let col_defs: Vec<String> = self
            .columns
            .iter()
            .map(|(name, spec)| spec.to_ddl_for(name, dialect))
            .collect();
        format!(
            "CREATE TABLE IF NOT EXISTS {} (\n  {}\n)",
            self.name,
            col_defs.join(",\n  ")
        )
    }

    fn insert_row(&self, row: Table) -> LuaResult<i64> {
        let mut cols = Vec::new();
        let mut placeholders = Vec::new();
        let mut params = Vec::new();

        for pair in row.pairs::<String, Value>() {
            let (k, v) = pair?;
            validate_ident(&k)?;
            cols.push(k);
            placeholders.push("?");
            params.push(lua_val_to_sql(v)?);
        }

        if cols.is_empty() {
            return Err(mlua::Error::RuntimeError(
                "ob:db insert requires at least one column".into(),
            ));
        }

        let sql = format!(
            "INSERT INTO {} ({}) VALUES ({})",
            self.name,
            cols.join(", "),
            placeholders.join(", ")
        );
        self.db.exec_insert_id(&sql, &params, &self.pk_col)
    }
}

impl UserData for OrbTable {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("create_sql", |_, this, ()| Ok(this.build_create_sql()));

        methods.add_method("create_table", |_, this, ()| {
            let ddl = this.build_create_sql();
            this.db.exec_sql(&ddl, &[])?;
            Ok(())
        });

        // DAO: Tasks:insert({ title = "..." }) -> id
        methods.add_method("insert", |_, this, row: Table| {
            let id = this.insert_row(row)?;
            Ok(id)
        });

        // DAO: Tasks:create({ title = "..." }) -> row criada
        methods.add_method("create", |lua, this, row: Table| {
            let id = this.insert_row(row)?;
            let sql = format!(
                "SELECT * FROM {} WHERE {} = ? LIMIT 1",
                this.name, this.pk_col
            );
            let rows = this.db.query_rows(lua, &sql, &[SqlValue::Integer(id)])?;
            if rows.raw_len() == 0 {
                Ok(Value::Nil)
            } else {
                rows.raw_get::<Value>(1)
            }
        });

        // DAO: Tasks:find(id) -> row | nil
        methods.add_method("find", |lua, this, id: Value| {
            let sql = format!(
                "SELECT * FROM {} WHERE {} = ? LIMIT 1",
                this.name, this.pk_col
            );
            let rows = this.db.query_rows(lua, &sql, &[lua_val_to_sql(id)?])?;
            if rows.raw_len() == 0 {
                Ok(Value::Nil)
            } else {
                rows.raw_get::<Value>(1)
            }
        });

        // DAO: Tasks:find_by({ email = "..." }) -> row | nil
        methods.add_method("find_by", |lua, this, filters: Table| {
            let (where_sql, params) = build_where_from_table(&filters)?;
            let sql = if where_sql.is_empty() {
                format!("SELECT * FROM {} LIMIT 1", this.name)
            } else {
                format!("SELECT * FROM {} WHERE {where_sql} LIMIT 1", this.name)
            };
            let rows = this.db.query_rows(lua, &sql, &params)?;
            if rows.raw_len() == 0 {
                Ok(Value::Nil)
            } else {
                rows.raw_get::<Value>(1)
            }
        });

        // DAO: Tasks:all() -> { row, ... }
        methods.add_method("all", |lua, this, ()| {
            let sql = format!("SELECT * FROM {}", this.name);
            this.db.query_rows(lua, &sql, &[])
        });

        // DAO: Tasks:count({ done = 0 }?) -> number
        methods.add_method("count", |lua, this, filters: Option<Table>| {
            let (where_sql, params) = match filters {
                Some(f) => build_where_from_table(&f)?,
                None => (String::new(), Vec::new()),
            };
            let sql = if where_sql.is_empty() {
                format!("SELECT COUNT(*) as total FROM {}", this.name)
            } else {
                format!(
                    "SELECT COUNT(*) as total FROM {} WHERE {where_sql}",
                    this.name
                )
            };
            let rows = this.db.query_rows(lua, &sql, &params)?;
            if rows.raw_len() == 0 {
                return Ok(0i64);
            }
            let first: Table = rows.raw_get(1)?;
            Ok(first.get::<i64>("total").unwrap_or(0))
        });

        // ActiveRecord / Eloquent: Tasks:exists({ email = "..." }) -> boolean
        methods.add_method("exists", |lua, this, filters: Option<Table>| {
            let (where_sql, params) = match filters {
                Some(f) => build_where_from_table(&f)?,
                None => (String::new(), Vec::new()),
            };
            let sql = if where_sql.is_empty() {
                format!("SELECT 1 FROM {} LIMIT 1", this.name)
            } else {
                format!("SELECT 1 FROM {} WHERE {where_sql} LIMIT 1", this.name)
            };
            let rows = this.db.query_rows(lua, &sql, &params)?;
            Ok(rows.raw_len() > 0)
        });

        // ActiveRecord / Eloquent: Tasks:destroy(id) -> boolean (deleta direto pela PK)
        methods.add_method("destroy", |_, this, id: Value| {
            let sql = format!("DELETE FROM {} WHERE {} = ?", this.name, this.pk_col);
            let changed = this.db.exec_sql(&sql, &[lua_val_to_sql(id)?])?;
            Ok(changed > 0)
        });

        // ActiveRecord / Eloquent: Tasks:toggle(id, "done") -> boolean (alterna coluna 0 <-> 1)
        methods.add_method("toggle", |_, this, (id, col): (Value, String)| {
            validate_ident(&col)?;
            let sql = format!(
                "UPDATE {} SET {col} = CASE WHEN {col} = 1 THEN 0 ELSE 1 END WHERE {} = ?",
                this.name, this.pk_col
            );
            let changed = this.db.exec_sql(&sql, &[lua_val_to_sql(id)?])?;
            Ok(changed > 0)
        });

        // ActiveRecord / Eloquent: Tasks:where({ done = 0 }) -> QueryBuilder direto (atalho sem :select())
        methods.add_method("where", |lua, this, filters: Table| {
            let (clause, params) = build_where_from_table(&filters)?;
            let mut wheres = Vec::new();
            if !clause.is_empty() {
                wheres.push(clause);
            }
            lua.create_userdata(QueryBuilder {
                state: Arc::new(Mutex::new(QueryState {
                    db: this.db.clone(),
                    table: this.name.clone(),
                    columns: Vec::new(),
                    joins: Vec::new(),
                    wheres,
                    params,
                    order_by: Vec::new(),
                    limit: None,
                    offset: None,
                })),
            })
        });

        // DSL: Tasks:select({ "tasks.id", "users.name as author" }?) -> QueryBuilder
        methods.add_method("select", |lua, this, cols: Option<Table>| {
            let mut col_list = Vec::new();
            if let Some(tbl) = cols {
                let len = tbl.raw_len();
                for i in 1..=len {
                    let c: String = tbl.raw_get(i)?;
                    validate_select_col(&c)?;
                    col_list.push(c);
                }
            }
            lua.create_userdata(QueryBuilder {
                state: Arc::new(Mutex::new(QueryState {
                    db: this.db.clone(),
                    table: this.name.clone(),
                    columns: col_list,
                    joins: Vec::new(),
                    wheres: Vec::new(),
                    params: Vec::new(),
                    order_by: Vec::new(),
                    limit: None,
                    offset: None,
                })),
            })
        });

        // DSL + ActiveRecord:
        // - Tasks:update(id, { done = 1 }) -> boolean (atualiza direto pela PK!)
        // - Tasks:update({ done = 1 }) -> UpdateBuilder (para `:where(...):exec()`)
        methods.add_method(
            "update",
            |lua, this, (first, second): (Value, Option<Table>)| {
                if let Some(values) = second {
                    let mut sets = Vec::new();
                    let mut params = Vec::new();
                    for pair in values.pairs::<String, Value>() {
                        let (k, v) = pair?;
                        validate_ident(&k)?;
                        sets.push(format!("{k} = ?"));
                        params.push(lua_val_to_sql(v)?);
                    }
                    if sets.is_empty() {
                        return Err(mlua::Error::RuntimeError(
                            "ob:db update requires at least one column".into(),
                        ));
                    }
                    params.push(lua_val_to_sql(first)?);
                    let sql = format!(
                        "UPDATE {} SET {} WHERE {} = ?",
                        this.name,
                        sets.join(", "),
                        this.pk_col
                    );
                    let changed = this.db.exec_sql(&sql, &params)?;
                    return Ok(Value::Boolean(changed > 0));
                }

                let Value::Table(values) = first else {
                    return Err(mlua::Error::RuntimeError(
                        "ob:db update expects (table) or (id, table)".into(),
                    ));
                };
                let mut sets = Vec::new();
                let mut set_params = Vec::new();
                for pair in values.pairs::<String, Value>() {
                    let (k, v) = pair?;
                    validate_ident(&k)?;
                    sets.push(format!("{k} = ?"));
                    set_params.push(lua_val_to_sql(v)?);
                }
                if sets.is_empty() {
                    return Err(mlua::Error::RuntimeError(
                        "ob:db update requires at least one column".into(),
                    ));
                }
                let ud = lua.create_userdata(UpdateBuilder {
                    state: Arc::new(Mutex::new(UpdateState {
                        db: this.db.clone(),
                        table: this.name.clone(),
                        sets,
                        set_params,
                        wheres: Vec::new(),
                        where_params: Vec::new(),
                    })),
                })?;
                Ok(Value::UserData(ud))
            },
        );

        // DSL: Tasks:delete() -> DeleteBuilder
        methods.add_method("delete", |lua, this, ()| {
            lua.create_userdata(DeleteBuilder {
                state: Arc::new(Mutex::new(DeleteState {
                    db: this.db.clone(),
                    table: this.name.clone(),
                    wheres: Vec::new(),
                    where_params: Vec::new(),
                })),
            })
        });
    }
}

// ============================================================================
// Fluent QueryBuilder / UpdateBuilder / DeleteBuilder
// ============================================================================

struct QueryState {
    db: OrbDb,
    table: String,
    columns: Vec<String>,
    joins: Vec<String>,
    wheres: Vec<String>,
    params: Vec<SqlValue>,
    order_by: Vec<String>,
    limit: Option<usize>,
    offset: Option<usize>,
}

#[derive(Clone)]
struct QueryBuilder {
    state: Arc<Mutex<QueryState>>,
}

impl QueryBuilder {
    fn build_select_sql(&self, force_limit: Option<usize>) -> (String, Vec<SqlValue>) {
        let st = self.state.lock().unwrap();
        let cols = if st.columns.is_empty() {
            "*".to_string()
        } else {
            st.columns.join(", ")
        };
        let mut sql = format!("SELECT {cols} FROM {}", st.table);
        for j in &st.joins {
            sql.push(' ');
            sql.push_str(j);
        }
        if !st.wheres.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&st.wheres.join(" AND "));
        }
        if !st.order_by.is_empty() {
            sql.push_str(" ORDER BY ");
            sql.push_str(&st.order_by.join(", "));
        }
        if let Some(lim) = force_limit.or(st.limit) {
            sql.push_str(&format!(" LIMIT {lim}"));
        }
        if let Some(off) = st.offset {
            sql.push_str(&format!(" OFFSET {off}"));
        }
        (sql, st.params.clone())
    }
}

impl UserData for QueryBuilder {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        // :join("users", "tasks.user_id", "users.id")
        methods.add_function(
            "join",
            |_, (ud, table, left_col, right_col): (AnyUserData, String, String, String)| {
                validate_ident(&table)?;
                validate_col_ref(&left_col)?;
                validate_col_ref(&right_col)?;
                {
                    let qb = ud.borrow::<QueryBuilder>()?;
                    qb.state
                        .lock()
                        .unwrap()
                        .joins
                        .push(format!("INNER JOIN {table} ON {left_col} = {right_col}"));
                }
                Ok(ud)
            },
        );

        // :left_join("users", "tasks.user_id", "users.id")
        methods.add_function(
            "left_join",
            |_, (ud, table, left_col, right_col): (AnyUserData, String, String, String)| {
                validate_ident(&table)?;
                validate_col_ref(&left_col)?;
                validate_col_ref(&right_col)?;
                {
                    let qb = ud.borrow::<QueryBuilder>()?;
                    qb.state
                        .lock()
                        .unwrap()
                        .joins
                        .push(format!("LEFT JOIN {table} ON {left_col} = {right_col}"));
                }
                Ok(ud)
            },
        );

        // :where({ done = 0 }) ou :where("id", ">", 5)
        methods.add_function(
            "where",
            |_, (ud, first, op, val): (AnyUserData, Value, Option<String>, Option<Value>)| {
                let qb = ud.borrow::<QueryBuilder>()?;
                let mut st = qb.state.lock().unwrap();
                match first {
                    Value::Table(tbl) => {
                        for pair in tbl.pairs::<String, Value>() {
                            let (k, v) = pair?;
                            validate_col_ref(&k)?;
                            if matches!(v, Value::Nil) {
                                st.wheres.push(format!("{k} IS NULL"));
                            } else {
                                st.wheres.push(format!("{k} = ?"));
                                st.params.push(lua_val_to_sql(v)?);
                            }
                        }
                    }
                    Value::String(col_s) => {
                        let col = col_s.to_str()?.to_string();
                        validate_col_ref(&col)?;
                        let operator = op.unwrap_or_else(|| "=".to_string());
                        validate_op(&operator)?;
                        let v = val.unwrap_or(Value::Nil);
                        st.wheres.push(format!("{col} {operator} ?"));
                        st.params.push(lua_val_to_sql(v)?);
                    }
                    _ => {
                        return Err(mlua::Error::RuntimeError(
                            "where() expects a table or (column, op, value)".into(),
                        ));
                    }
                }
                drop(st);
                drop(qb);
                Ok(ud)
            },
        );

        // :where_like("title", "%orb%")
        methods.add_function(
            "where_like",
            |_, (ud, col, pattern): (AnyUserData, String, String)| {
                validate_col_ref(&col)?;
                {
                    let qb = ud.borrow::<QueryBuilder>()?;
                    let mut st = qb.state.lock().unwrap();
                    st.wheres.push(format!("{col} LIKE ?"));
                    st.params.push(SqlValue::Text(pattern));
                }
                Ok(ud)
            },
        );

        // :where_or_like({ "title", "description" }, "%orb%")
        methods.add_function(
            "where_or_like",
            |_, (ud, cols, pattern): (AnyUserData, Table, String)| {
                let mut clauses = Vec::new();
                let mut new_params = Vec::new();
                let len = cols.raw_len();
                for i in 1..=len {
                    let c: String = cols.raw_get(i)?;
                    validate_col_ref(&c)?;
                    clauses.push(format!("{c} LIKE ?"));
                    new_params.push(SqlValue::Text(pattern.clone()));
                }
                if !clauses.is_empty() {
                    let qb = ud.borrow::<QueryBuilder>()?;
                    let mut st = qb.state.lock().unwrap();
                    st.wheres.push(format!("({})", clauses.join(" OR ")));
                    st.params.extend(new_params);
                }
                Ok(ud)
            },
        );

        // :order_by("id", "desc")
        methods.add_function(
            "order_by",
            |_, (ud, col, dir): (AnyUserData, String, Option<String>)| {
                validate_col_ref(&col)?;
                let d = dir
                    .unwrap_or_else(|| "asc".to_string())
                    .to_ascii_uppercase();
                if d != "ASC" && d != "DESC" {
                    return Err(mlua::Error::RuntimeError(format!(
                        "order_by direction must be 'asc' or 'desc', got '{d}'"
                    )));
                }
                {
                    let qb = ud.borrow::<QueryBuilder>()?;
                    qb.state.lock().unwrap().order_by.push(format!("{col} {d}"));
                }
                Ok(ud)
            },
        );

        methods.add_function("limit", |_, (ud, n): (AnyUserData, usize)| {
            ud.borrow::<QueryBuilder>()?.state.lock().unwrap().limit = Some(n);
            Ok(ud)
        });

        methods.add_function("offset", |_, (ud, n): (AnyUserData, usize)| {
            ud.borrow::<QueryBuilder>()?.state.lock().unwrap().offset = Some(n);
            Ok(ud)
        });

        methods.add_method("all", |lua, this, ()| {
            let (sql, params) = this.build_select_sql(None);
            let db = this.state.lock().unwrap().db.clone();
            db.query_rows(lua, &sql, &params)
        });

        methods.add_method("first", |lua, this, ()| {
            let (sql, params) = this.build_select_sql(Some(1));
            let db = this.state.lock().unwrap().db.clone();
            let rows = db.query_rows(lua, &sql, &params)?;
            if rows.raw_len() == 0 {
                Ok(Value::Nil)
            } else {
                rows.raw_get::<Value>(1)
            }
        });

        methods.add_method("count", |lua, this, ()| {
            let (sql, params, db) = {
                let st = this.state.lock().unwrap();
                let mut s = format!("SELECT COUNT(*) as total FROM {}", st.table);
                if !st.wheres.is_empty() {
                    s.push_str(" WHERE ");
                    s.push_str(&st.wheres.join(" AND "));
                }
                (s, st.params.clone(), st.db.clone())
            };
            let rows = db.query_rows(lua, &sql, &params)?;
            if rows.raw_len() == 0 {
                return Ok(0i64);
            }
            let first: Table = rows.raw_get(1)?;
            Ok(first.get::<i64>("total").unwrap_or(0))
        });
    }
}

struct UpdateState {
    db: OrbDb,
    table: String,
    sets: Vec<String>,
    set_params: Vec<SqlValue>,
    wheres: Vec<String>,
    where_params: Vec<SqlValue>,
}

#[derive(Clone)]
struct UpdateBuilder {
    state: Arc<Mutex<UpdateState>>,
}

impl UserData for UpdateBuilder {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_function("where", |_, (ud, filters): (AnyUserData, Table)| {
            let (clause, params) = build_where_from_table(&filters)?;
            if !clause.is_empty() {
                let ub = ud.borrow::<UpdateBuilder>()?;
                let mut st = ub.state.lock().unwrap();
                st.wheres.push(clause);
                st.where_params.extend(params);
            }
            Ok(ud)
        });

        methods.add_method("exec", |_, this, ()| {
            let st = this.state.lock().unwrap();
            let mut sql = format!("UPDATE {} SET {}", st.table, st.sets.join(", "));
            if !st.wheres.is_empty() {
                sql.push_str(" WHERE ");
                sql.push_str(&st.wheres.join(" AND "));
            }
            let mut all_params = st.set_params.clone();
            all_params.extend(st.where_params.clone());
            st.db.exec_sql(&sql, &all_params)
        });
    }
}

struct DeleteState {
    db: OrbDb,
    table: String,
    wheres: Vec<String>,
    where_params: Vec<SqlValue>,
}

#[derive(Clone)]
struct DeleteBuilder {
    state: Arc<Mutex<DeleteState>>,
}

impl UserData for DeleteBuilder {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_function("where", |_, (ud, filters): (AnyUserData, Table)| {
            let (clause, params) = build_where_from_table(&filters)?;
            if !clause.is_empty() {
                let db_b = ud.borrow::<DeleteBuilder>()?;
                let mut st = db_b.state.lock().unwrap();
                st.wheres.push(clause);
                st.where_params.extend(params);
            }
            Ok(ud)
        });

        methods.add_method("exec", |_, this, ()| {
            let st = this.state.lock().unwrap();
            let mut sql = format!("DELETE FROM {}", st.table);
            if !st.wheres.is_empty() {
                sql.push_str(" WHERE ");
                sql.push_str(&st.wheres.join(" AND "));
            }
            st.db.exec_sql(&sql, &st.where_params)
        });
    }
}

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

// ============================================================================
// Helpers & validation
// ============================================================================

fn validate_ident(name: &str) -> LuaResult<()> {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(mlua::Error::RuntimeError(format!(
            "ob:db invalid SQL identifier '{name}'"
        )));
    }
    Ok(())
}

/// Aceita `col` ou `table.col`
fn validate_col_ref(name: &str) -> LuaResult<()> {
    if let Some((t, c)) = name.split_once('.') {
        validate_ident(t)?;
        validate_ident(c)
    } else {
        validate_ident(name)
    }
}

/// Aceita `col`, `table.col`, `table.*`, ou `table.col as alias`
fn validate_select_col(expr: &str) -> LuaResult<()> {
    let trimmed = expr.trim();
    if trimmed == "*" {
        return Ok(());
    }
    if let Some((lhs, alias)) = trimmed
        .split_once(" as ")
        .or_else(|| trimmed.split_once(" AS "))
    {
        validate_col_ref(lhs.trim())?;
        return validate_ident(alias.trim());
    }
    if let Some(prefix) = trimmed.strip_suffix(".*") {
        return validate_ident(prefix);
    }
    validate_col_ref(trimmed)
}

fn validate_op(op: &str) -> LuaResult<()> {
    if matches!(
        op,
        "=" | "!=" | "<>" | "<" | "<=" | ">" | ">=" | "LIKE" | "like"
    ) {
        Ok(())
    } else {
        Err(mlua::Error::RuntimeError(format!(
            "ob:db unsupported operator '{op}'"
        )))
    }
}

fn lua_val_to_sql(v: Value) -> LuaResult<SqlValue> {
    Ok(match v {
        Value::Nil => SqlValue::Null,
        Value::Boolean(b) => SqlValue::Integer(if b { 1 } else { 0 }),
        Value::Integer(n) => SqlValue::Integer(n as i64),
        Value::Number(f) => SqlValue::Real(f),
        Value::String(s) => SqlValue::Text(s.to_str()?.to_string()),
        other => SqlValue::Text(format!("{other:?}")),
    })
}

fn lua_table_to_sql_params(params: Option<Table>) -> LuaResult<Vec<SqlValue>> {
    let mut out = Vec::new();
    let Some(tbl) = params else {
        return Ok(out);
    };
    let len = tbl.raw_len();
    for i in 1..=len {
        let v: Value = tbl.raw_get(i)?;
        out.push(lua_val_to_sql(v)?);
    }
    Ok(out)
}

fn build_where_from_table(tbl: &Table) -> LuaResult<(String, Vec<SqlValue>)> {
    let mut clauses = Vec::new();
    let mut params = Vec::new();
    for pair in tbl.pairs::<String, Value>() {
        let (k, v) = pair?;
        validate_col_ref(&k)?;
        if matches!(v, Value::Nil) {
            clauses.push(format!("{k} IS NULL"));
        } else {
            clauses.push(format!("{k} = ?"));
            params.push(lua_val_to_sql(v)?);
        }
    }
    Ok((clauses.join(" AND "), params))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crate::permissions::Permissions;
    use crate::runtime::OrbRuntime;

    #[test]
    fn rewrites_pg_placeholders_and_generates_multi_dialect_ddl() {
        use super::{ColumnSpec, DbDialect, rewrite_pg_placeholders};
        assert_eq!(
            rewrite_pg_placeholders(
                "SELECT * FROM users WHERE email = ? AND bio != 'what?' AND id = ?"
            ),
            "SELECT * FROM users WHERE email = $1 AND bio != 'what?' AND id = $2"
        );

        // A `?` inside a comment is not a placeholder.
        assert_eq!(
            rewrite_pg_placeholders("SELECT * FROM t -- ? not a placeholder\n WHERE b = ?"),
            "SELECT * FROM t -- ? not a placeholder\n WHERE b = $1"
        );
        assert_eq!(
            rewrite_pg_placeholders("SELECT * FROM t /* ? neither is this */ WHERE b = ?"),
            "SELECT * FROM t /* ? neither is this */ WHERE b = $1"
        );

        // A `?` inside a dollar-quoted string is not a placeholder.
        assert_eq!(
            rewrite_pg_placeholders("SELECT $$a ?$$ FROM t WHERE b = ?"),
            "SELECT $$a ?$$ FROM t WHERE b = $1"
        );
        assert_eq!(
            rewrite_pg_placeholders("SELECT $tag$a ?$tag$ FROM t WHERE b = ?"),
            "SELECT $tag$a ?$tag$ FROM t WHERE b = $1"
        );

        // A doubled quote keeps the string open, so the `?` after it stays literal.
        assert_eq!(
            rewrite_pg_placeholders("SELECT 'it''s a ?' FROM t WHERE b = ?"),
            "SELECT 'it''s a ?' FROM t WHERE b = $1"
        );
        assert_eq!(
            DbDialect::from_target("postgres://u:p@localhost/app"),
            DbDialect::Postgres
        );
        assert_eq!(
            DbDialect::from_target("postgresql://localhost/app"),
            DbDialect::Postgres
        );
        assert_eq!(
            DbDialect::from_target("mysql://u:p@localhost/app"),
            DbDialect::Mysql
        );
        assert_eq!(DbDialect::from_target("storage/app.db"), DbDialect::Sqlite);

        let mut id_col = ColumnSpec::new("INTEGER");
        id_col.primary_key = true;
        id_col.auto_increment = true;
        assert_eq!(
            id_col.to_ddl_for("id", DbDialect::Sqlite),
            "id INTEGER PRIMARY KEY AUTOINCREMENT"
        );
        assert_eq!(
            id_col.to_ddl_for("id", DbDialect::Postgres),
            "id BIGSERIAL PRIMARY KEY"
        );
        assert_eq!(
            id_col.to_ddl_for("id", DbDialect::Mysql),
            "id BIGINT PRIMARY KEY AUTO_INCREMENT"
        );
    }

    #[tokio::test]
    async fn exposed_style_schema_dsl_dao_and_transaction() {
        let rt =
            OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new()).unwrap();

        let script = r#"
            local db_mod = require("ob:db")
            local db = db_mod.connect(":memory:")

            local Tasks = db:table("tasks", {
                id = db_mod.integer():primary_key():auto_increment(),
                title = db_mod.text():not_null(),
                priority = db_mod.text():default("medium"),
                done = db_mod.boolean():default(false),
                created_at = db_mod.datetime():default_now(),
            })

            db:create_tables(Tasks)

            -- DAO create + find
            local t1 = Tasks:create({ title = "Exposed DSL", priority = "high" })
            assert(t1.id == 1)
            assert(t1.title == "Exposed DSL")
            assert(t1.done == 0)

            -- Transaction commit
            db:transaction(function()
                Tasks:insert({ title = "Segunda tarefa", priority = "low" })
                Tasks:insert({ title = "Terceira tarefa", priority = "high" })
            end)
            assert(Tasks:count() == 3)
            assert(Tasks:count({ priority = "high" }) == 2)

            -- Transaction rollback on error
            local ok = pcall(function()
                db:transaction(function()
                    Tasks:insert({ title = "Vai dar rollback" })
                    error("boom")
                end)
            end)
            assert(not ok)
            assert(Tasks:count() == 3)

            -- Fluent DSL select
            local found = Tasks:select()
                :where({ priority = "high" })
                :where_like("title", "%Exposed%")
                :order_by("id", "desc")
                :all()
            assert(#found == 1)
            assert(found[1].id == t1.id)

            -- Update & Delete DSL + ActiveRecord shortcuts
            local updated = Tasks:update({ done = 1 }):where({ id = t1.id }):exec()
            assert(updated == 1)
            assert(Tasks:find(t1.id).done == 1)

            assert(Tasks:toggle(t1.id, "done") == true)
            assert(Tasks:find(t1.id).done == 0)

            assert(Tasks:update(t1.id, { title = "Updated direct" }) == true)
            assert(Tasks:find(t1.id).title == "Updated direct")
            assert(Tasks:exists({ title = "Updated direct" }) == true)
            assert(#Tasks:where({ priority = "high" }):all() == 2)

            assert(Tasks:destroy(t1.id) == true)
            assert(Tasks:find(t1.id) == nil)

            -- Fluent JOIN test
            local Users = db:table("users", {
                id = db_mod.integer():primary_key():auto_increment(),
                name = db_mod.text():not_null(),
            })
            local Notes = db:table("notes", {
                id = db_mod.integer():primary_key():auto_increment(),
                user_id = db_mod.integer():not_null():references("users", "id"),
                body = db_mod.text():not_null(),
            })
            db:create_tables(Users, Notes)
            local u = Users:create({ name = "Ada" })
            Notes:create({ user_id = u.id, body = "Hello JOIN" })

            local joined = Notes:select({ "notes.id", "notes.body", "users.name as author" })
                :join("users", "notes.user_id", "users.id")
                :where("notes.id", "=", 1)
                :where_like("users.name", "Ad%")
                :order_by("notes.id", "desc")
                :all()
            assert(#joined == 1)
            assert(joined[1].body == "Hello JOIN")
            assert(joined[1].author == "Ada")
        "#;

        rt.eval_source(script, "@ob_db_test").await.unwrap();
    }
}
