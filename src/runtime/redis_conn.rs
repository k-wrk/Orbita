//! Opening a Redis connection that cannot wait for ever.
//!
//! The client library sends a handshake when it connects and waits for the answer with no time
//! limit, so a server that accepts the connection and says nothing (a Redis behind a firewall that
//! drops packets, or one that is frozen) would hold the caller for ever. These helpers cap the
//! connect, and then every read and write on the connection.

use std::sync::mpsc;
use std::time::Duration;

/// Connects, then bounds each read and write by `io`. Blocks as long as the server takes.
pub(crate) fn open(client: &redis::Client, io: Duration) -> Result<redis::Connection, String> {
    let conn = client
        .get_connection_with_timeout(io)
        .map_err(|e| e.to_string())?;
    conn.set_read_timeout(Some(io)).map_err(|e| e.to_string())?;
    conn.set_write_timeout(Some(io))
        .map_err(|e| e.to_string())?;
    Ok(conn)
}

/// Like [`open`], but gives up after `limit` even if the server is stuck in the handshake. The
/// attempt then ends on its own thread when the server closes the socket.
pub(crate) fn open_bounded(
    client: &redis::Client,
    io: Duration,
    limit: Duration,
) -> Result<redis::Connection, String> {
    let (tx, rx) = mpsc::channel();
    let client = client.clone();
    std::thread::spawn(move || {
        let _ = tx.send(open(&client, io));
    });
    rx.recv_timeout(limit)
        .unwrap_or_else(|_| Err(format!("redis did not answer within {}s", limit.as_secs())))
}
