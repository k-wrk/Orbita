//! The `[queue]` section of `config.toml` (see `ob:queue`).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct QueueConfig {
    /// `database` (default), `sync`, `redis`, `sqs`, `rabbitmq`, or a driver registered from Lua.
    #[serde(default = "default_driver")]
    pub driver: String,
    /// Database the `database` driver uses: empty = the application database (`[database]`).
    #[serde(default)]
    pub connection: String,
    /// How long finished jobs are kept before `ob queue prune` / the worker removes them.
    #[serde(default = "default_keep_done")]
    pub keep_done: String,
    /// How long failed jobs are kept.
    #[serde(default = "default_keep_failed")]
    pub keep_failed: String,
    /// Where locks, rate limits and results live for brokers that cannot hold them:
    /// `database` or `redis`. Empty = the application database.
    #[serde(default)]
    pub store: String,
    /// A Lua module that registers custom drivers (`queue.register_driver`).
    #[serde(default)]
    pub driver_module: String,
    /// Connection URL for the `redis` driver (and the `redis` store).
    #[serde(default)]
    pub redis_url: String,
    /// `sqs`: region, optional endpoint, queue name prefix.
    #[serde(default)]
    pub sqs_region: String,
    #[serde(default)]
    pub sqs_endpoint: String,
    #[serde(default)]
    pub prefix: String,
    /// `rabbitmq`: `amqp://user:pass@host:5672/vhost`.
    #[serde(default)]
    pub amqp_url: String,
}

impl Default for QueueConfig {
    fn default() -> Self {
        Self {
            driver: default_driver(),
            connection: String::new(),
            keep_done: default_keep_done(),
            keep_failed: default_keep_failed(),
            store: String::new(),
            driver_module: String::new(),
            redis_url: String::new(),
            sqs_region: String::new(),
            sqs_endpoint: String::new(),
            prefix: String::new(),
            amqp_url: String::new(),
        }
    }
}

fn default_driver() -> String {
    "database".to_string()
}

fn default_keep_done() -> String {
    "1d".to_string()
}

fn default_keep_failed() -> String {
    "14d".to_string()
}
