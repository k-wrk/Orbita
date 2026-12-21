use super::*;

// ============================================================================
// Pool of driver threads
// ============================================================================

#[derive(Clone)]
pub(super) struct MongoPool {
    pub(super) drivers: Arc<Vec<Driver>>,
    pub(super) next: Arc<AtomicUsize>,
    pub(super) timeout: std::time::Duration,
    /// Whether server-side JavaScript operators (`$where`, `$function`, …) may
    /// be used in filters and pipelines. Off by default: they execute code
    /// inside the database process.
    pub(super) allow_server_side_js: bool,
    /// Default maximum number of documents returned by `find` / `aggregate`.
    pub(super) default_limit: u64,
    /// Database the connection points at (from the URI path).
    pub(super) database: String,
}

impl MongoPool {
    pub(super) fn new(
        uri: &str,
        size: usize,
        timeout: std::time::Duration,
        allow_server_side_js: bool,
        default_limit: u64,
    ) -> Result<Self, String> {
        let mut drivers = Vec::with_capacity(size);
        for _ in 0..size {
            drivers.push(Driver::spawn(uri)?);
        }
        let pool = Self {
            drivers: Arc::new(drivers),
            next: Arc::new(AtomicUsize::new(0)),
            timeout,
            allow_server_side_js,
            default_limit,
            database: database_name_from_uri(uri),
        };

        // M-19: validate the connection eagerly. The driver thread connects
        // asynchronously, so without this the caller would get a "successful"
        // client and only discover a bad host, port or password on the first
        // operation (with the real reason buried in stderr).
        pool.ping()?;

        Ok(pool)
    }

    /// Pings the server through a driver thread, surfacing connection errors.
    pub(super) fn ping(&self) -> Result<(), String> {
        let (reply_tx, reply_rx) = channel();
        self.driver()
            .tx
            .send(Cmd {
                db: self.database.clone(),
                coll: String::new(),
                action: Action::Ping,
                reply: Some(reply_tx),
            })
            .map_err(|_| {
                "ob:mongo: could not reach the MongoDB server — check the host, port and credentials"
                    .to_string()
            })?;
        match reply_rx.recv_timeout(self.timeout) {
            Ok(Ok(Bson::Boolean(true))) => Ok(()),
            Ok(Ok(_)) => {
                Err("ob:mongo: the server did not confirm the connection check".to_string())
            }
            Ok(Err(e)) => Err(format!("ob:mongo: could not reach the MongoDB server: {e}")),
            Err(e) => Err(format!(
                "ob:mongo: could not reach the MongoDB server (timeout after {:?}): {e}",
                self.timeout
            )),
        }
    }

    pub(super) fn driver(&self) -> &Driver {
        let idx = self.next.fetch_add(1, Ordering::Relaxed) % self.drivers.len();
        &self.drivers[idx]
    }

    /// Dispatches an action to a driver thread and waits for its reply.
    pub(super) fn call(&self, db: &str, coll: &str, action: Action) -> Result<Bson, String> {
        let (reply_tx, reply_rx) = channel();
        self.driver()
            .tx
            .send(Cmd {
                db: db.to_string(),
                coll: coll.to_string(),
                action,
                reply: Some(reply_tx),
            })
            .map_err(|_| "ob:mongo: driver thread is not running".to_string())?;
        reply_rx
            .recv_timeout(self.timeout)
            .map_err(|e| format!("ob:mongo: request failed: {e}"))?
    }

    /// Dispatches an action to a driver thread and awaits its reply without holding the Lua VM.
    pub(super) async fn call_async(
        &self,
        db: String,
        coll: String,
        action: Action,
    ) -> Result<Bson, String> {
        let pool = self.clone();
        tokio::task::spawn_blocking(move || pool.call(&db, &coll, action))
            .await
            .map_err(|e| format!("ob:mongo: worker task failed: {e}"))?
    }
}
