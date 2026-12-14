//! The `rabbitmq` driver: AMQP 0-9-1 through `lapin`.
//!
//! Per queue `q` (with prefix `orbita.`):
//!   `orbita.q`            durable **quorum** queue with the ready jobs
//!   `orbita.q.wait.<s>`   durable queues whose messages expire after `s` seconds and are
//!                         dead-lettered into `orbita.q` (the delay mechanism, no plugin needed)
//!   `orbita.q.failed`     jobs that ran out of tries, with the error in the message
//!
//! A worker takes a message with `basic.get` and acknowledges it when the job ends. If the worker
//! dies, the broker closes its channel and returns the message to the queue; a quorum queue then
//! tells how many times it was delivered (`x-delivery-count`), which is what counts the attempts of
//! a job that keeps killing its worker. A delay is served by the longest wait queue that fits;
//! when a message comes back early (the delay was longer than the queue's TTL) it is sent to the
//! next smaller one, so a delay is exact to about a second.
//!
//! RabbitMQ has no lease: an unacknowledged message stays with its channel for as long as the
//! connection lives, and the job's own `timeout` is what ends a job that hangs.

use std::collections::HashSet;
use std::sync::Mutex;

use lapin::options::{
    BasicAckOptions, BasicGetOptions, BasicPublishOptions, BasicRejectOptions,
    ConfirmSelectOptions, QueueDeclareOptions, QueuePurgeOptions,
};
use lapin::types::{AMQPValue, FieldTable, LongString};
use lapin::{BasicProperties, Channel, Connection, ConnectionProperties};
use mlua::{Lua, Result as LuaResult};

use super::driver::{Capabilities, Driver, JobStatus, PushOutcome, QueueStats};
use super::http_bridge::Bridge;
use super::job::{Job, JobId, now_ms};

/// Seconds of the wait queues, shortest first.
const BUCKETS: &[u64] = &[1, 2, 5, 10, 30, 60, 300, 900, 3600, 14_400, 43_200, 86_400];

fn rt(what: &str, e: impl std::fmt::Display) -> mlua::Error {
    mlua::Error::RuntimeError(format!("ob:queue rabbitmq {what}: {e}"))
}

/// The wait queue (in seconds) for a message that must wait `remaining_ms`; `None` when it is due
/// within a second and can go straight to the queue.
pub fn wait_bucket(remaining_ms: i64) -> Option<u64> {
    let secs = remaining_ms / 1000;
    BUCKETS.iter().rev().find(|b| (**b as i64) <= secs).copied()
}

pub struct RabbitDriver {
    _connection: Connection,
    bridge: Bridge,
    channel: Channel,
    prefix: String,
    declared: Mutex<HashSet<String>>,
}

fn amqp_u64(v: &AMQPValue) -> Option<u64> {
    match v {
        AMQPValue::LongLongInt(n) => u64::try_from(*n).ok(),
        AMQPValue::LongInt(n) => u64::try_from(*n).ok(),
        AMQPValue::LongUInt(n) => Some(u64::from(*n)),
        AMQPValue::ShortInt(n) => u64::try_from(*n).ok(),
        AMQPValue::ShortUInt(n) => Some(u64::from(*n)),
        AMQPValue::Timestamp(n) => Some(*n),
        _ => None,
    }
}

impl RabbitDriver {
    pub fn open(url: &str, prefix: &str) -> LuaResult<Self> {
        if url.is_empty() {
            return Err(rt(
                "connect",
                "set [queue] amqp_url (amqp://user:password@host:5672/vhost)",
            ));
        }
        let bridge = Bridge::new().map_err(|e| rt("runtime", e))?;
        let (connection, channel) = bridge
            .call(async {
                let conn = Connection::connect(url, ConnectionProperties::default()).await?;
                let channel = conn.create_channel().await?;
                channel
                    .confirm_select(ConfirmSelectOptions::default())
                    .await?;
                Ok::<_, lapin::Error>((conn, channel))
            })
            .map_err(|e| rt("connect", redact(&e.to_string())))?;
        Ok(Self {
            _connection: connection,
            bridge,
            channel,
            prefix: if prefix.is_empty() { "orbita." } else { prefix }.to_string(),
            declared: Mutex::new(HashSet::new()),
        })
    }

    fn name(&self, queue: &str) -> String {
        format!("{}{queue}", self.prefix)
    }

    fn declare(&self, name: &str, args: FieldTable) -> LuaResult<()> {
        let mut seen = self
            .declared
            .lock()
            .map_err(|_| rt("declare", "lock poisoned"))?;
        if seen.contains(name) {
            return Ok(());
        }
        let ch = self.channel.clone();
        let n = name.to_string();
        self.bridge
            .call(async move {
                ch.queue_declare(
                    n.as_str().into(),
                    QueueDeclareOptions {
                        durable: true,
                        ..Default::default()
                    },
                    args,
                )
                .await
            })
            .map_err(|e| rt("queue.declare", format!("{name}: {e}")))?;
        seen.insert(name.to_string());
        Ok(())
    }

    /// The main (quorum) queue of `queue`.
    fn main(&self, queue: &str) -> LuaResult<String> {
        let name = self.name(queue);
        let mut args = FieldTable::default();
        args.insert(
            "x-queue-type".into(),
            AMQPValue::LongString(LongString::from("quorum")),
        );
        self.declare(&name, args)?;
        Ok(name)
    }

    /// The `.failed` queues to look at: `default` and every queue this process has used (RabbitMQ
    /// cannot list queues by prefix without its management API).
    fn failed_queues(&self) -> LuaResult<Vec<String>> {
        let mut names: Vec<String> = vec!["default".into()];
        let suffix = ".failed";
        if let Ok(seen) = self.declared.lock() {
            for n in seen.iter() {
                if let Some(q) = n
                    .strip_suffix(suffix)
                    .and_then(|n| n.strip_prefix(&self.prefix))
                    && !names.iter().any(|x| x == q)
                {
                    names.push(q.to_string());
                }
            }
        }
        names.into_iter().map(|q| self.failed_queue(&q)).collect()
    }

    fn failed_queue(&self, queue: &str) -> LuaResult<String> {
        let name = format!("{}.failed", self.name(queue));
        self.declare(&name, FieldTable::default())?;
        Ok(name)
    }

    fn wait_queue(&self, queue: &str, secs: u64) -> LuaResult<String> {
        let main = self.main(queue)?;
        let name = format!("{main}.wait.{secs}");
        let mut args = FieldTable::default();
        args.insert(
            "x-message-ttl".into(),
            AMQPValue::LongLongInt((secs * 1000) as i64),
        );
        args.insert(
            "x-dead-letter-exchange".into(),
            AMQPValue::LongString(LongString::from("")),
        );
        args.insert(
            "x-dead-letter-routing-key".into(),
            AMQPValue::LongString(LongString::from(main.as_str())),
        );
        self.declare(&name, args)?;
        Ok(name)
    }

    fn publish(&self, routing_key: &str, job: &Job, headers: FieldTable) -> LuaResult<()> {
        let body = serde_json::to_vec(job).map_err(|e| rt("job", e))?;
        let ch = self.channel.clone();
        let key = routing_key.to_string();
        self.bridge
            .call(async move {
                let props = BasicProperties::default()
                    .with_delivery_mode(2)
                    .with_content_type("application/json".into())
                    .with_headers(headers);
                ch.basic_publish(
                    "".into(),
                    key.as_str().into(),
                    BasicPublishOptions::default(),
                    &body,
                    props,
                )
                .await?
                .await
            })
            .map_err(|e| rt("publish", e))?;
        Ok(())
    }

    /// Where a message that becomes ready at `available_at` is published: the queue itself, or the
    /// wait queue that gets it there.
    fn route(&self, job: &Job) -> LuaResult<String> {
        match wait_bucket(job.available_at - now_ms()) {
            Some(secs) => self.wait_queue(&job.queue, secs),
            None => self.main(&job.queue),
        }
    }

    fn tag(job: &Job) -> LuaResult<u64> {
        job.reservation
            .as_deref()
            .and_then(|t| t.parse().ok())
            .ok_or_else(|| rt("job", "has no delivery tag"))
    }

    fn settle(&self, job: &Job) -> LuaResult<()> {
        let (ch, tag) = (self.channel.clone(), Self::tag(job)?);
        self.bridge
            .call(async move { ch.basic_ack(tag, BasicAckOptions::default()).await })
            .map_err(|e| {
                rt(
                    "ack",
                    format!("{e} (the channel was closed: the job will be delivered again)"),
                )
            })
    }

    fn count(&self, name: &str) -> LuaResult<i64> {
        let ch = self.channel.clone();
        let n = name.to_string();
        let q = self
            .bridge
            .call(async move {
                ch.queue_declare(
                    n.as_str().into(),
                    QueueDeclareOptions {
                        passive: true,
                        durable: true,
                        ..Default::default()
                    },
                    FieldTable::default(),
                )
                .await
            })
            .map_err(|e| rt("queue.declare", e))?;
        Ok(i64::from(q.message_count()))
    }

    /// One `basic.get`: the next message of `queue`, or `None`.
    fn get(&self, queue: &str) -> LuaResult<Option<lapin::message::BasicGetMessage>> {
        let ch = self.channel.clone();
        let q = queue.to_string();
        self.bridge
            .call(async move {
                ch.basic_get(q.as_str().into(), BasicGetOptions { no_ack: false })
                    .await
            })
            .map_err(|e| rt("basic.get", e))
    }
}

/// Hides the password of an `amqp://user:password@host` URL in an error message.
fn redact(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.to_ascii_lowercase().find("amqp") {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let end = tail.find(char::is_whitespace).unwrap_or(tail.len());
        let url = &tail[..end];
        match (url.find("://"), url.rfind('@')) {
            (Some(s), Some(a)) if a > s => {
                out.push_str(&url[..s + 3]);
                out.push_str("***@");
                out.push_str(&url[a + 1..]);
            }
            _ => out.push_str(url),
        }
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

impl Driver for RabbitDriver {
    fn name(&self) -> &str {
        "rabbitmq"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            delay: true,
            stats: true,
            failed: true,
            ..Capabilities::default()
        }
    }

    fn push(&self, _lua: &Lua, job: &Job) -> LuaResult<PushOutcome> {
        let id = match &job.id {
            Some(id) => id.text(),
            None => crate::runtime::request_id::generate(),
        };
        let mut stored = job.clone();
        stored.id = Some(JobId::Str(id.clone()));
        let key = self.route(&stored)?;
        self.publish(&key, &stored, FieldTable::default())?;
        Ok(PushOutcome::Pushed(JobId::Str(id)))
    }

    fn reserve(
        &self,
        _lua: &Lua,
        queues: &[String],
        limit: usize,
        _lease: Option<u64>,
    ) -> LuaResult<Vec<Job>> {
        let mut out = Vec::new();
        for q in queues {
            let main = self.main(q)?;
            // Messages that came back from a wait queue too early are sent on, not delivered.
            let mut looked = 0;
            while out.len() < limit && looked < limit * 4 + 20 {
                looked += 1;
                let Some(msg) = self.get(&main)? else {
                    break;
                };
                let delivery = &msg.delivery;
                let mut job: Job = match serde_json::from_slice(&delivery.data) {
                    Ok(j) => j,
                    Err(_) => {
                        // Not a job: drop it rather than deliver it forever.
                        let (ch, tag) = (self.channel.clone(), delivery.delivery_tag);
                        let _ = self.bridge.call(async move {
                            ch.basic_reject(tag, BasicRejectOptions { requeue: false })
                                .await
                        });
                        continue;
                    }
                };
                let tag = delivery.delivery_tag;
                if job.available_at - now_ms() >= 1000 {
                    let key = self.route(&job)?;
                    self.publish(&key, &job, FieldTable::default())?;
                    let ch = self.channel.clone();
                    self.bridge
                        .call(async move { ch.basic_ack(tag, BasicAckOptions::default()).await })
                        .map_err(|e| rt("ack", e))?;
                    continue;
                }
                let redeliveries = delivery
                    .properties
                    .headers()
                    .as_ref()
                    .and_then(|h| h.inner().get("x-delivery-count"))
                    .and_then(amqp_u64)
                    .unwrap_or(0) as u32;
                // `attempts` in the body is what earlier retries carried over.
                job.attempts += 1 + redeliveries;
                job.reservation = Some(tag.to_string());
                if job.attempts > job.tries {
                    let mut dead = job.clone();
                    dead.attempts = job.tries;
                    dead.context = Some(
                        serde_json::json!({ "error": "the worker died on the last attempt", "request": job.context })
                            .to_string(),
                    );
                    let failed = self.failed_queue(&job.queue)?;
                    self.publish(&failed, &dead, FieldTable::default())?;
                    self.settle(&job)?;
                    continue;
                }
                out.push(job);
            }
        }
        Ok(out)
    }

    fn ack(&self, _lua: &Lua, job: &Job, _result: Option<&str>) -> LuaResult<()> {
        self.settle(job)
    }

    /// A retry: a new message that carries the attempts made, in the wait queue for the delay.
    fn release(&self, _lua: &Lua, job: &Job, delay_secs: u64, _error: &str) -> LuaResult<()> {
        let mut again = job.clone();
        again.reservation = None;
        again.available_at = now_ms() + (delay_secs as i64) * 1000;
        let key = self.route(&again)?;
        self.publish(&key, &again, FieldTable::default())?;
        self.settle(job)
    }

    fn requeue(&self, lua: &Lua, job: &Job, delay_secs: u64) -> LuaResult<()> {
        let mut back = job.clone();
        back.attempts = job.attempts.saturating_sub(1);
        self.release(lua, &back, delay_secs, "").and(Ok(()))
    }

    fn fail(&self, _lua: &Lua, job: &Job, error: &str) -> LuaResult<()> {
        let mut dead = job.clone();
        dead.reservation = None;
        dead.context = Some(
            serde_json::json!({ "error": error, "failed_at": now_ms(), "request": job.context })
                .to_string(),
        );
        let failed = self.failed_queue(&job.queue)?;
        self.publish(&failed, &dead, FieldTable::default())?;
        self.settle(job)
    }

    fn stats(&self, _lua: &Lua, queue: Option<&str>) -> LuaResult<QueueStats> {
        let q = queue.unwrap_or("default");
        let mut pending = self.count(&self.main(q)?)?;
        for secs in BUCKETS {
            let name = format!("{}.wait.{secs}", self.name(q));
            if self.declared.lock().is_ok_and(|d| d.contains(&name)) {
                pending += self.count(&name)?;
            }
        }
        Ok(QueueStats {
            pending,
            running: 0,
            done: 0,
            failed: self.count(&self.failed_queue(q)?)?,
            oldest_age: 0,
        })
    }

    fn failed(&self, _lua: &Lua, limit: usize) -> LuaResult<Vec<JobStatus>> {
        let mut seen = Vec::new();
        let mut out = Vec::new();
        'queues: for failed in self.failed_queues()? {
            while out.len() < limit.clamp(1, 100) {
                let Some(msg) = self.get(&failed)? else {
                    continue 'queues;
                };
                seen.push(msg.delivery.delivery_tag);
                if let Ok(job) = serde_json::from_slice::<Job>(&msg.delivery.data) {
                    let error = job
                        .context
                        .as_deref()
                        .and_then(|c| serde_json::from_str::<serde_json::Value>(c).ok())
                        .and_then(|c| c["error"].as_str().map(String::from));
                    out.push(JobStatus {
                        id: job
                            .id
                            .clone()
                            .unwrap_or(JobId::Str(msg.delivery.delivery_tag.to_string())),
                        name: job.name,
                        queue: job.queue,
                        status: "failed".into(),
                        attempts: job.tries,
                        tries: job.tries,
                        created_at: job.created_at,
                        started_at: None,
                        finished_at: None,
                        last_error: error,
                        result: None,
                    });
                }
            }
        }
        // Peeking: put them all back.
        for tag in seen {
            let ch = self.channel.clone();
            let _ = self.bridge.call(async move {
                ch.basic_reject(tag, BasicRejectOptions { requeue: true })
                    .await
            });
        }
        Ok(out)
    }

    fn retry(&self, _lua: &Lua, id: Option<&JobId>) -> LuaResult<usize> {
        if id.is_some() {
            return Err(super::driver::unsupported(
                "rabbitmq",
                "retrying one job (use `retry all`)",
            ));
        }
        let mut moved = 0;
        for failed in self.failed_queues()? {
            while let Some(msg) = self.get(&failed)? {
                if let Ok(mut job) = serde_json::from_slice::<Job>(&msg.delivery.data) {
                    job.attempts = 0;
                    job.reservation = None;
                    job.available_at = now_ms();
                    let key = self.main(&job.queue)?;
                    self.publish(&key, &job, FieldTable::default())?;
                    moved += 1;
                }
                let (ch, tag) = (self.channel.clone(), msg.delivery.delivery_tag);
                self.bridge
                    .call(async move { ch.basic_ack(tag, BasicAckOptions::default()).await })
                    .map_err(|e| rt("ack", e))?;
            }
        }
        Ok(moved)
    }

    fn flush(&self, _lua: &Lua) -> LuaResult<usize> {
        let mut total = 0usize;
        for failed in self.failed_queues()? {
            let ch = self.channel.clone();
            let n = self
                .bridge
                .call(async move {
                    ch.queue_purge(failed.as_str().into(), QueuePurgeOptions::default())
                        .await
                })
                .map_err(|e| rt("queue.purge", e))?;
            total += n as usize;
        }
        Ok(total)
    }

    #[cfg(test)]
    fn reset_for_tests(&self, _lua: &Lua) -> LuaResult<()> {
        for q in ["default", "high", "low"] {
            let mut names = vec![self.main(q)?, self.failed_queue(q)?];
            for secs in BUCKETS {
                let name = format!("{}.wait.{secs}", self.name(q));
                if self.declared.lock().is_ok_and(|d| d.contains(&name)) {
                    names.push(name);
                }
            }
            for n in names {
                let ch = self.channel.clone();
                self.bridge
                    .call(async move {
                        ch.queue_purge(n.as_str().into(), QueuePurgeOptions::default())
                            .await
                    })
                    .map_err(|e| rt("queue.purge", e))?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_delay_goes_to_the_longest_wait_queue_that_fits() {
        assert_eq!(wait_bucket(0), None);
        assert_eq!(wait_bucket(999), None);
        assert_eq!(wait_bucket(1_000), Some(1));
        assert_eq!(wait_bucket(7_500), Some(5));
        assert_eq!(wait_bucket(61_000), Some(60));
        assert_eq!(wait_bucket(3_600_000), Some(3600));
        assert_eq!(wait_bucket(3 * 86_400_000), Some(86_400));
    }

    #[test]
    fn the_password_of_a_url_is_not_shown_in_an_error() {
        let shown =
            redact("failed to connect to amqp://orbita:s3cret@mq.example:5672/prod: refused");
        assert!(!shown.contains("s3cret"), "{shown}");
        assert!(
            shown.contains("amqp://***@mq.example:5672/prod:"),
            "{shown}"
        );
        assert_eq!(redact("no url here"), "no url here");
    }

    #[test]
    fn delivery_counts_are_read_from_any_integer_type() {
        assert_eq!(amqp_u64(&AMQPValue::LongLongInt(3)), Some(3));
        assert_eq!(amqp_u64(&AMQPValue::LongInt(2)), Some(2));
        assert_eq!(amqp_u64(&AMQPValue::LongUInt(1)), Some(1));
        assert_eq!(amqp_u64(&AMQPValue::Boolean(true)), None);
    }
}
