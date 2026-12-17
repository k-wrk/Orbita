//! The PostgreSQL connection thread: one `tokio-postgres` client on a private single-thread runtime.
//!
//! The synchronous `postgres` crate wraps the same client but runs one statement at a time. Driving the
//! client directly lets a batch of statements go out together, so a request that needs twenty rows pays
//! one round trip instead of twenty (`db:batch`). The thread is not inside any runtime, as before, so
//! `block_on` is legal here.
use super::*;
use tokio_postgres::{Client, NoTls, Socket, tls::MakeTlsConnect};

/// What a statement of a batch answered: the rows it returned, or how many rows it changed.
pub(super) enum BatchOut {
    Rows(Vec<postgres::Row>),
    Count(u64),
}

/// The prepared statements of one connection, by SQL text.
type StmtCache = std::collections::HashMap<String, postgres::Statement>;

/// Most statements one connection keeps prepared; past it the cache starts over, so a route that builds
/// its SQL from user input cannot grow it without bound.
pub(super) const PG_STMT_CACHE_MAX: usize = 256;

enum Kind {
    Execute,
    Query,
    QueryOne,
}

enum Out {
    Count(u64),
    Rows(Vec<postgres::Row>),
    One(Option<postgres::Row>),
}

async fn open<T>(url: &str, tls: T) -> Result<Client, tokio_postgres::Error>
where
    T: MakeTlsConnect<Socket> + 'static,
    T::Stream: Send + 'static,
{
    let config: tokio_postgres::Config = url.parse()?;
    let (client, connection) = config.connect(tls).await?;
    tokio::spawn(async move {
        let _ = connection.await;
    });
    Ok(client)
}

/// Connects to PostgreSQL, honouring the `sslmode` parameter of the URL.
///
/// * `disable` — plaintext (the historical behaviour of this driver).
/// * `prefer`  — try TLS, fall back to plaintext when the server refuses it.
/// * `require` / `verify-ca` / `verify-full` — TLS is mandatory; the
///   connection fails rather than silently downgrading to plaintext.
async fn connect(target: &str) -> Result<Client, String> {
    use crate::runtime::db::pg_tls::{RustlsConnect, SslMode, rewrite_sslmode};

    let mode = SslMode::from_url(target);
    // The driver only understands `disable|prefer|require`; the stricter modes are enforced by the
    // connector, so they are passed down as `require` (TLS mandatory).
    let url = rewrite_sslmode(target, mode);

    if !mode.is_encrypted() {
        return open(&url, NoTls)
            .await
            .map_err(|e| format!("ob:db postgres connect (no TLS): {}", describe_pg_error(&e)));
    }
    let tls = RustlsConnect::new(mode).map_err(|e| format!("ob:db postgres connect: {e}"))?;
    match mode {
        SslMode::Prefer => match open(&url, tls).await {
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
                let plain = rewrite_sslmode(target, SslMode::Disable);
                open(&plain, NoTls).await.map_err(|e| {
                    format!("ob:db postgres connect (no TLS): {}", describe_pg_error(&e))
                })
            }
        },
        _ => open(&url, tls).await.map_err(|e| {
            format!(
                "ob:db postgres connect (TLS required): {}",
                describe_pg_error(&e)
            )
        }),
    }
}

pub(super) fn pg_driver_loop(
    target: String,
    rx: std::sync::mpsc::Receiver<PgCmd>,
    connect_error: Arc<Mutex<Option<String>>>,
) {
    let fail = |e: String| {
        // Keep the reason so the caller can report it instead of only writing it to stderr.
        if let Ok(mut slot) = connect_error.lock() {
            *slot = Some(e.clone());
        }
        eprintln!("ob:db postgres connect failed: {e}");
    };
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => return fail(format!("ob:db postgres runtime: {e}")),
    };
    let client = match rt.block_on(connect(&target)) {
        Ok(c) => c,
        Err(e) => return fail(e),
    };

    // Bound how long a single statement may run, so a runaway query is cancelled by the server instead
    // of wedging this thread.
    let _ = rt.block_on(client.batch_execute(&format!(
        "SET statement_timeout = {PG_STATEMENT_TIMEOUT_MS}"
    )));

    // Statements already prepared on this connection: preparing is a round trip to the server, and a
    // route runs the same few statements over and over.
    let mut cache = StmtCache::new();

    while let Ok(cmd) = rx.recv() {
        match cmd {
            PgCmd::Execute { sql, params, reply } => {
                let r = rt.block_on(run_one(&client, &mut cache, Kind::Execute, &sql, &params));
                reply.send(r.map(|o| match o {
                    Out::Count(n) => n,
                    _ => 0,
                }));
            }
            PgCmd::Query { sql, params, reply } => {
                let r = rt.block_on(run_one(&client, &mut cache, Kind::Query, &sql, &params));
                reply.send(r.map(|o| match o {
                    Out::Rows(rows) => rows,
                    _ => Vec::new(),
                }));
            }
            PgCmd::QueryOne { sql, params, reply } => {
                let r = rt.block_on(run_one(&client, &mut cache, Kind::QueryOne, &sql, &params));
                reply.send(r.map(|o| match o {
                    Out::One(row) => row,
                    _ => None,
                }));
            }
            PgCmd::Batch { items, reply } => {
                reply.send(rt.block_on(run_batch(&client, &mut cache, &items)));
            }
            PgCmd::Ping { reply } => {
                reply.send(Ok(()));
            }
            PgCmd::Shutdown => break,
        }
    }
}

/// The prepared form of `sql` on this connection, preparing it the first time.
async fn prepared(
    client: &Client,
    cache: &mut StmtCache,
    sql: &str,
) -> Result<postgres::Statement, String> {
    if let Some(stmt) = cache.get(sql) {
        return Ok(stmt.clone());
    }
    if cache.len() >= PG_STMT_CACHE_MAX {
        cache.clear();
    }
    let stmt = client.prepare(sql).await.map_err(|e| pg_error_text(&e))?;
    cache.insert(sql.to_string(), stmt.clone());
    Ok(stmt)
}

/// Runs one statement. When the server says the cached statement no longer fits (the schema changed
/// under it), the entry is dropped and the statement is prepared again, once.
async fn run_one(
    client: &Client,
    cache: &mut StmtCache,
    kind: Kind,
    sql: &str,
    params: &[SqlValue],
) -> Result<Out, String> {
    for attempt in 0..2 {
        let cached = cache.contains_key(sql);
        let stmt = prepared(client, cache, sql).await?;
        let boxed = super::pg_coerce::bind(stmt.params(), params, pg_param_box)?;
        let refs: Vec<&(dyn postgres::types::ToSql + Sync)> =
            boxed.iter().map(|b| b.as_ref()).collect();
        let r = match kind {
            Kind::Execute => client.execute(&stmt, &refs).await.map(Out::Count),
            Kind::Query => client.query(&stmt, &refs).await.map(Out::Rows),
            Kind::QueryOne => client.query_opt(&stmt, &refs).await.map(Out::One),
        };
        match r {
            Ok(v) => return Ok(v),
            Err(e) if attempt == 0 && cached && statement_is_stale(&e) => {
                cache.remove(sql);
            }
            Err(e) => return Err(pg_error_text(&e)),
        }
    }
    Err("ob:db postgres: the statement could not be prepared".to_string())
}

/// Runs several statements together: they all go out before the first answer is read, so the batch costs
/// one round trip however many statements it holds. Each statement is its own implicit transaction, and
/// one that fails does not stop the others; inside `db:transaction` they share the transaction.
async fn run_batch(
    client: &Client,
    cache: &mut StmtCache,
    items: &[(String, PgParams)],
) -> Result<Vec<BatchOut>, String> {
    let mut stmts = Vec::with_capacity(items.len());
    let mut bound = Vec::with_capacity(items.len());
    for (sql, params) in items {
        let stmt = prepared(client, cache, sql).await?;
        bound.push(super::pg_coerce::bind(stmt.params(), params, pg_param_box)?);
        stmts.push(stmt);
    }
    let runs = stmts
        .iter()
        .zip(bound.iter())
        .map(|(stmt, boxed)| async move {
            let refs: Vec<&(dyn postgres::types::ToSql + Sync)> =
                boxed.iter().map(|b| b.as_ref()).collect();
            if stmt.columns().is_empty() {
                client.execute(stmt, &refs).await.map(BatchOut::Count)
            } else {
                client.query(stmt, &refs).await.map(BatchOut::Rows)
            }
        });
    futures_util::future::try_join_all(runs).await.map_err(|e| {
        // The batch may have failed on a statement the schema changed under.
        cache.clear();
        pg_error_text(&e)
    })
}

/// Whether the server rejected a cached statement because it changed underneath it: a cached plan whose
/// result type moved (0A000) or a statement name the server no longer knows (26000).
fn statement_is_stale(e: &postgres::Error) -> bool {
    matches!(e.code().map(|c| c.code()), Some("0A000") | Some("26000"))
}
