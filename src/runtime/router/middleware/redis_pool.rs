//! Connections of the Redis rate limit, kept between requests.
//!
//! One connection per request costs a TCP (and TLS) handshake each time, which is what made a slow
//! Redis turn into seconds per request. Connections are taken from a small idle list and put back
//! after a good answer; a failed one is dropped. When Redis cannot be reached, requests skip it for a
//! moment and follow `on_error` at once, so a Redis that is down does not add its timeout to every
//! request.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

const MAX_IDLE: usize = 16;
const IO_TIMEOUT: Duration = Duration::from_secs(2);
/// The client library waits for the server's answer to its handshake without any limit, so the whole
/// connect gets a hard one.
const CONNECT_LIMIT: Duration = Duration::from_secs(3);
const BACKOFF: Duration = Duration::from_secs(1);

const SCRIPT: &str = "local c = redis.call('INCR', KEYS[1]); \
                      if c == 1 then redis.call('EXPIRE', KEYS[1], ARGV[1]) end; \
                      return c";

pub(super) struct Pool {
    client: redis::Client,
    idle: Mutex<Vec<redis::Connection>>,
    down_until: Mutex<Option<Instant>>,
    /// A connect that outlived `CONNECT_LIMIT` is still running on its own thread: no second one starts
    /// until it ends, so a silent server leaves at most one thread behind.
    connecting: Arc<AtomicBool>,
}

impl Pool {
    pub(super) fn new(client: redis::Client) -> Self {
        Pool {
            client,
            idle: Mutex::new(Vec::new()),
            down_until: Mutex::new(None),
            connecting: Arc::new(AtomicBool::new(false)),
        }
    }

    fn connect(&self) -> Result<redis::Connection, String> {
        if self.connecting.swap(true, Ordering::SeqCst) {
            return Err("a connection to redis is still being made".into());
        }
        let (tx, rx) = mpsc::channel();
        let client = self.client.clone();
        let flag = self.connecting.clone();
        std::thread::spawn(move || {
            let made = client
                .get_connection_with_timeout(IO_TIMEOUT)
                .and_then(|conn| {
                    // A slow Redis answers late, not never: bound the wait on the socket too.
                    conn.set_read_timeout(Some(IO_TIMEOUT))?;
                    conn.set_write_timeout(Some(IO_TIMEOUT))?;
                    Ok(conn)
                })
                .map_err(|e| e.to_string());
            flag.store(false, Ordering::SeqCst);
            let _ = tx.send(made);
        });
        match rx.recv_timeout(CONNECT_LIMIT) {
            Ok(result) => result,
            Err(_) => Err("redis did not answer the connection in time".into()),
        }
    }

    fn mark_down(&self) {
        *self.down_until.lock().unwrap() = Some(Instant::now() + BACKOFF);
    }

    fn run(conn: &mut redis::Connection, key: &str, window_secs: u64) -> redis::RedisResult<i64> {
        redis::Script::new(SCRIPT)
            .key(key)
            .arg(window_secs as i64)
            .invoke(conn)
    }

    /// Counts one hit on `key` and returns the count in the current window.
    pub(super) fn hit(&self, key: &str, window_secs: u64) -> Result<i64, String> {
        if let Some(until) = *self.down_until.lock().unwrap()
            && Instant::now() < until
        {
            return Err("redis is unavailable (trying again shortly)".into());
        }
        let reused = self.idle.lock().unwrap().pop();
        let (mut conn, was_idle) = match reused {
            Some(c) => (c, true),
            None => match self.connect() {
                Ok(c) => (c, false),
                Err(e) => {
                    self.mark_down();
                    return Err(e);
                }
            },
        };
        let result = match Self::run(&mut conn, key, window_secs) {
            // An idle connection may have been closed by the server in the meantime: once more on a new one.
            Err(_) if was_idle => {
                drop(conn);
                match self.connect() {
                    Ok(c) => {
                        conn = c;
                        Self::run(&mut conn, key, window_secs)
                    }
                    Err(e) => {
                        self.mark_down();
                        return Err(e);
                    }
                }
            }
            other => other,
        };
        match result {
            Ok(count) => {
                let mut idle = self.idle.lock().unwrap();
                if idle.len() < MAX_IDLE {
                    idle.push(conn);
                }
                Ok(count)
            }
            Err(e) => {
                if e.is_io_error() || e.is_connection_dropped() || e.is_timeout() {
                    self.mark_down();
                }
                Err(e.to_string())
            }
        }
    }
}
