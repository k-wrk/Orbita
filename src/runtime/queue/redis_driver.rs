//! The `redis` driver: Redis Streams with a consumer group, plus a sorted set for delayed jobs.
//!
//! Per queue `q` (with prefix `orbita`):
//!   `orbita:q:stream`   the ready jobs; consumer group `workers`; an entry holds only the job id
//!   `orbita:q:delayed`  ZSET job id -> time it becomes ready (retries and `delay`)
//!   `orbita:q:stats`    HASH pending / running counters
//!   `orbita:q:done`, `orbita:q:failed`   ZSET job id -> finish time
//!   `orbita:job:<id>`   HASH with the envelope, the status, the attempts and the lease
//!
//! A worker that dies leaves its entry pending in the group. Once the job's lease has run out,
//! another worker claims the entry (`XCLAIM`) and the job is delivered again. Every state change is
//! one Lua script, so a late acknowledgement from a worker that lost its lease is refused.
//! Needs Redis 6.2 or newer (Valkey works too).

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use mlua::{Lua, Result as LuaResult};
use redis::Script;

use super::driver::{Capabilities, Driver, JobStatus, PushOutcome, QueueStats, Store};
use super::job::{Job, JobId, now_ms};
use super::redis_scripts as scripts;

const GROUP: &str = "workers";

fn rt(what: &str, e: impl std::fmt::Display) -> mlua::Error {
    mlua::Error::RuntimeError(format!("ob:queue redis {what}: {e}"))
}

type Conn = Arc<Mutex<redis::Connection>>;

fn with<T>(
    conn: &Conn,
    what: &str,
    f: impl FnOnce(&mut redis::Connection) -> redis::RedisResult<T>,
) -> LuaResult<T> {
    let mut guard = conn
        .lock()
        .map_err(|_| rt(what, "connection lock poisoned"))?;
    f(&mut guard).map_err(|e| rt(what, e))
}

pub struct RedisDriver {
    conn: Conn,
    prefix: String,
    keep_done: u64,
    keep_failed: u64,
    ready: Mutex<HashSet<String>>,
    consumer: String,
    store: Arc<RedisStore>,
}

pub struct RedisStore {
    conn: Conn,
    prefix: String,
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

impl RedisDriver {
    pub fn open(url: &str, prefix: &str, keep_done: u64, keep_failed: u64) -> LuaResult<Self> {
        let client = redis::Client::open(url).map_err(|e| rt("connect", e))?;
        let conn: Conn = Arc::new(Mutex::new(
            client.get_connection().map_err(|e| rt("connect", e))?,
        ));
        let prefix = if prefix.is_empty() { "orbita" } else { prefix }.to_string();
        Ok(Self {
            store: Arc::new(RedisStore {
                conn: conn.clone(),
                prefix: prefix.clone(),
            }),
            conn,
            prefix,
            keep_done,
            keep_failed,
            ready: Mutex::new(HashSet::new()),
            consumer: crate::runtime::request_id::generate(),
        })
    }

    fn key(&self, queue: &str, kind: &str) -> String {
        format!("{}:{queue}:{kind}", self.prefix)
    }

    fn job_key(&self, id: &str) -> String {
        format!("{}:job:{id}", self.prefix)
    }

    fn id_text(job: &Job) -> LuaResult<String> {
        job.id
            .as_ref()
            .map(JobId::text)
            .ok_or_else(|| rt("job", "has no id"))
    }

    /// Creates the stream and the consumer group the first time a queue is used.
    fn ensure(&self, queue: &str) -> LuaResult<()> {
        let mut seen = self
            .ready
            .lock()
            .map_err(|_| rt("ensure", "lock poisoned"))?;
        if seen.contains(queue) {
            return Ok(());
        }
        let stream = self.key(queue, "stream");
        let made: redis::RedisResult<String> = with_raw(&self.conn, |c| {
            redis::cmd("XGROUP")
                .arg("CREATE")
                .arg(&stream)
                .arg(GROUP)
                .arg("0")
                .arg("MKSTREAM")
                .query(c)
        });
        if let Err(e) = made
            && !e.to_string().contains("BUSYGROUP")
        {
            return Err(rt("XGROUP CREATE", e));
        }
        seen.insert(queue.to_string());
        Ok(())
    }

    fn move_due_jobs(&self, queue: &str, now: i64) -> LuaResult<()> {
        let script = Script::new(scripts::PROMOTE);
        with(&self.conn, "promote", |c| {
            script
                .key(self.key(queue, "delayed"))
                .key(self.key(queue, "stream"))
                .arg(now)
                .arg(format!("{}:job:", self.prefix))
                .invoke::<i64>(c)
        })?;
        Ok(())
    }

    /// Takes over the entries whose lease ran out.
    fn reclaim(&self, queue: &str, now: i64, lease_ms: i64, room: usize) -> LuaResult<Vec<Job>> {
        let stream = self.key(queue, "stream");
        let pending: Vec<(String, String, u64, u64)> = with(&self.conn, "XPENDING", |c| {
            redis::cmd("XPENDING")
                .arg(&stream)
                .arg(GROUP)
                .arg("-")
                .arg("+")
                .arg(room.max(1) * 4 + 100)
                .query(c)
        })?;
        let mut out = Vec::new();
        for (entry, ..) in pending {
            let fields: Vec<(String, Vec<(String, String)>)> = with(&self.conn, "XRANGE", |c| {
                redis::cmd("XRANGE")
                    .arg(&stream)
                    .arg(&entry)
                    .arg(&entry)
                    .query(c)
            })?;
            let Some(id) = fields
                .first()
                .and_then(|(_, f)| f.iter().find(|(k, _)| k == "id"))
                .map(|(_, v)| v.clone())
            else {
                with(&self.conn, "XACK", |c| {
                    redis::cmd("XACK")
                        .arg(&stream)
                        .arg(GROUP)
                        .arg(&entry)
                        .query::<i64>(c)
                })?;
                continue;
            };
            // Only a job whose lease is over is taken, and only if nobody took it since we looked.
            let (lease, seen): (Option<i64>, Option<String>) = with(&self.conn, "HMGET", |c| {
                redis::cmd("HMGET")
                    .arg(self.job_key(&id))
                    .arg("lease_until")
                    .arg("reservation")
                    .query(c)
            })?;
            if lease.is_none_or(|l| l > now) {
                continue;
            }
            let claimed: Vec<redis::Value> = with(&self.conn, "XCLAIM", |c| {
                redis::cmd("XCLAIM")
                    .arg(&stream)
                    .arg(GROUP)
                    .arg(&self.consumer)
                    .arg(0)
                    .arg(&entry)
                    .query(c)
            })?;
            if claimed.is_empty() {
                continue; // another worker got there first
            }
            if let Some(job) = self.start(
                queue,
                &entry,
                &id,
                now,
                lease_ms,
                seen.as_deref().unwrap_or(""),
            )? {
                out.push(job);
            }
        }
        Ok(out)
    }

    /// Marks an entry as running (or fails it when it has no attempts left) and returns the job.
    fn start(
        &self,
        queue: &str,
        entry: &str,
        id: &str,
        now: i64,
        lease_ms: i64,
        expect: &str,
    ) -> LuaResult<Option<Job>> {
        let script = Script::new(scripts::START);
        let token = crate::runtime::request_id::generate();
        let reply: Option<(String, u32)> = with(&self.conn, "claim", |c| {
            script
                .key(self.job_key(id))
                .key(self.key(queue, "stream"))
                .key(self.key(queue, "stats"))
                .key(self.key(queue, "failed"))
                .arg(&token)
                .arg(lease_ms)
                .arg(now)
                .arg(GROUP)
                .arg(entry)
                .arg(id)
                .arg(expect)
                .invoke(c)
        })?;
        let Some((data, attempts)) = reply else {
            return Ok(None);
        };
        let mut job: Job = serde_json::from_str(&data).map_err(|e| rt("job data", e))?;
        job.attempts = attempts;
        job.reservation = Some(token);
        Ok(Some(job))
    }

    fn row_status(&self, id: &str) -> LuaResult<Option<JobStatus>> {
        let fields: Vec<(String, String)> = with(&self.conn, "HGETALL", |c| {
            redis::cmd("HGETALL").arg(self.job_key(id)).query(c)
        })?;
        if fields.is_empty() {
            return Ok(None);
        }
        let get = |k: &str| fields.iter().find(|(f, _)| f == k).map(|(_, v)| v.clone());
        let num = |k: &str| get(k).and_then(|v| v.parse::<i64>().ok());
        Ok(Some(JobStatus {
            id: JobId::Str(id.to_string()),
            name: get("name").unwrap_or_default(),
            queue: get("queue").unwrap_or_default(),
            status: get("status").unwrap_or_default(),
            attempts: num("attempts").unwrap_or(0) as u32,
            tries: num("tries").unwrap_or(0) as u32,
            created_at: num("created_at").unwrap_or(0),
            started_at: num("started_at"),
            finished_at: num("finished_at"),
            last_error: get("last_error"),
            result: get("result"),
        }))
    }

    fn queues(&self) -> LuaResult<Vec<String>> {
        with(&self.conn, "SMEMBERS", |c| {
            redis::cmd("SMEMBERS")
                .arg(format!("{}:queues", self.prefix))
                .query(c)
        })
    }

    fn finish_script(
        &self,
        script: &Script,
        job: &Job,
        keys: &[String],
        args: &[String],
    ) -> LuaResult<()> {
        let mut inv = script.prepare_invoke();
        inv.key(self.job_key(&Self::id_text(job)?));
        for k in keys {
            inv.key(k);
        }
        inv.arg(job.reservation.clone().unwrap_or_default());
        for a in args {
            inv.arg(a);
        }
        let ok: i64 = with(&self.conn, "finish", |c| inv.invoke(c))?;
        if ok == 0 {
            return Err(rt(
                "lease",
                format!(
                    "job {} is no longer reserved by this worker (its lease expired)",
                    Self::id_text(job)?
                ),
            ));
        }
        Ok(())
    }
}

fn with_raw<T>(
    conn: &Conn,
    f: impl FnOnce(&mut redis::Connection) -> redis::RedisResult<T>,
) -> redis::RedisResult<T> {
    let mut guard = conn.lock().expect("redis connection lock");
    f(&mut guard)
}

impl Driver for RedisDriver {
    fn name(&self) -> &str {
        "redis"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            delay: true,
            unique: true,
            status: true,
            stats: true,
            failed: true,
            prune: true,
            pause: true,
            leases: true,
            delay_max: None,
        }
    }

    fn store(&self) -> Option<Arc<dyn Store>> {
        Some(self.store.clone())
    }

    fn push(&self, _lua: &Lua, job: &Job) -> LuaResult<PushOutcome> {
        self.ensure(&job.queue)?;
        let id = match &job.id {
            Some(id) => id.text(),
            None => crate::runtime::request_id::generate(),
        };
        let mut stored = job.clone();
        stored.id = Some(JobId::Str(id.clone()));
        let data = serde_json::to_string(&stored).map_err(|e| rt("job data", e))?;
        let script = Script::new(scripts::PUSH);
        with(&self.conn, "push", |c| {
            script
                .key(self.job_key(&id))
                .key(self.key(&job.queue, "stream"))
                .key(self.key(&job.queue, "delayed"))
                .key(self.key(&job.queue, "stats"))
                .key(format!("{}:queues", self.prefix))
                .arg(&id)
                .arg(&data)
                .arg(job.available_at)
                .arg(now_ms())
                .arg(&job.queue)
                .arg(&job.name)
                .arg(job.tries)
                .arg(job.timeout)
                .invoke::<i64>(c)
        })?;
        Ok(PushOutcome::Pushed(JobId::Str(id)))
    }

    fn reserve(
        &self,
        _lua: &Lua,
        queues: &[String],
        limit: usize,
        lease_secs: Option<u64>,
    ) -> LuaResult<Vec<Job>> {
        let now = now_ms();
        // `lease_secs` or, when absent, the job's own timeout + 30 s (decided in the script).
        let lease_ms = lease_secs.map_or(-1, |l| (l * 1000) as i64);
        let paused: HashSet<String> = self.paused(_lua)?.into_iter().collect();
        let mut out: Vec<Job> = Vec::new();
        for q in queues {
            if out.len() >= limit {
                break;
            }
            if paused.contains(q) {
                continue;
            }
            self.ensure(q)?;
            self.move_due_jobs(q, now)?;
            out.extend(self.reclaim(q, now, lease_ms, limit - out.len())?);
            let want = limit.saturating_sub(out.len());
            if want == 0 {
                break;
            }
            let reply: redis::streams::StreamReadReply = with(&self.conn, "XREADGROUP", |c| {
                redis::cmd("XREADGROUP")
                    .arg("GROUP")
                    .arg(GROUP)
                    .arg(&self.consumer)
                    .arg("COUNT")
                    .arg(want)
                    .arg("STREAMS")
                    .arg(self.key(q, "stream"))
                    .arg(">")
                    .query(c)
            })?;
            for key in reply.keys {
                for entry in key.ids {
                    let Some(redis::Value::BulkString(raw)) = entry.map.get("id") else {
                        continue;
                    };
                    let id = String::from_utf8_lossy(raw).to_string();
                    if let Some(job) = self.start(q, &entry.id, &id, now, lease_ms, "")? {
                        out.push(job);
                    }
                }
            }
        }
        Ok(out)
    }

    fn ack(&self, _lua: &Lua, job: &Job, result: Option<&str>) -> LuaResult<()> {
        let script = Script::new(scripts::ACK);
        self.finish_script(
            &script,
            job,
            &[
                self.key(&job.queue, "stream"),
                self.key(&job.queue, "stats"),
                self.key(&job.queue, "done"),
            ],
            &[
                now_ms().to_string(),
                result.unwrap_or("").to_string(),
                GROUP.to_string(),
                Self::id_text(job)?,
                self.keep_done.to_string(),
            ],
        )
    }

    fn release(&self, lua: &Lua, job: &Job, delay_secs: u64, error: &str) -> LuaResult<()> {
        self.release_with(lua, job, delay_secs, error, false)
    }

    fn requeue(&self, lua: &Lua, job: &Job, delay_secs: u64) -> LuaResult<()> {
        self.release_with(lua, job, delay_secs, "", true)
    }

    fn fail(&self, _lua: &Lua, job: &Job, error: &str) -> LuaResult<()> {
        let script = Script::new(scripts::FAIL);
        self.finish_script(
            &script,
            job,
            &[
                self.key(&job.queue, "stream"),
                self.key(&job.queue, "stats"),
                self.key(&job.queue, "failed"),
            ],
            &[
                now_ms().to_string(),
                error.to_string(),
                GROUP.to_string(),
                Self::id_text(job)?,
                self.keep_failed.to_string(),
            ],
        )
    }

    fn stats(&self, _lua: &Lua, queue: Option<&str>) -> LuaResult<QueueStats> {
        let queues = match queue {
            Some(q) => vec![q.to_string()],
            None => self.queues()?,
        };
        let mut st = QueueStats::default();
        let now = now_ms();
        for q in queues {
            let counters: Vec<(String, i64)> = with(&self.conn, "HGETALL", |c| {
                redis::cmd("HGETALL").arg(self.key(&q, "stats")).query(c)
            })?;
            for (k, v) in counters {
                match k.as_str() {
                    "pending" => st.pending += v.max(0),
                    "running" => st.running += v.max(0),
                    _ => {}
                }
            }
            for (kind, slot) in [("done", &mut st.done), ("failed", &mut st.failed)] {
                *slot += with(&self.conn, "ZCARD", |c| {
                    redis::cmd("ZCARD").arg(self.key(&q, kind)).query::<i64>(c)
                })?;
            }
            let first: Vec<(String, Vec<(String, String)>)> = with(&self.conn, "XRANGE", |c| {
                redis::cmd("XRANGE")
                    .arg(self.key(&q, "stream"))
                    .arg("-")
                    .arg("+")
                    .arg("COUNT")
                    .arg(1)
                    .query(c)
            })?;
            if let Some((entry, _)) = first.first()
                && let Some(ms) = entry.split('-').next().and_then(|m| m.parse::<i64>().ok())
            {
                st.oldest_age = st.oldest_age.max(((now - ms) / 1000).max(0));
            }
        }
        Ok(st)
    }

    fn status(&self, _lua: &Lua, id: &JobId) -> LuaResult<Option<JobStatus>> {
        self.row_status(&id.text())
    }

    fn failed(&self, _lua: &Lua, limit: usize) -> LuaResult<Vec<JobStatus>> {
        let mut found: Vec<JobStatus> = Vec::new();
        for q in self.queues()? {
            let ids: Vec<String> = with(&self.conn, "ZREVRANGE", |c| {
                redis::cmd("ZREVRANGE")
                    .arg(self.key(&q, "failed"))
                    .arg(0)
                    .arg(limit as i64 - 1)
                    .query(c)
            })?;
            for id in ids {
                if let Some(s) = self.row_status(&id)? {
                    found.push(s);
                }
            }
        }
        found.sort_by_key(|s| std::cmp::Reverse(s.finished_at.unwrap_or(0)));
        found.truncate(limit);
        Ok(found)
    }

    fn retry(&self, _lua: &Lua, id: Option<&JobId>) -> LuaResult<usize> {
        let mut count = 0;
        for q in self.queues()? {
            let ids: Vec<String> = match id {
                Some(i) => vec![i.text()],
                None => with(&self.conn, "ZRANGE", |c| {
                    redis::cmd("ZRANGE")
                        .arg(self.key(&q, "failed"))
                        .arg(0)
                        .arg(-1)
                        .query(c)
                })?,
            };
            for jid in ids {
                let removed: i64 = with(&self.conn, "ZREM", |c| {
                    redis::cmd("ZREM")
                        .arg(self.key(&q, "failed"))
                        .arg(&jid)
                        .query(c)
                })?;
                if removed == 0 {
                    continue;
                }
                let entry: String = with(&self.conn, "XADD", |c| {
                    redis::cmd("XADD")
                        .arg(self.key(&q, "stream"))
                        .arg("*")
                        .arg("id")
                        .arg(&jid)
                        .query(c)
                })?;
                with(&self.conn, "HSET", |c| {
                    redis::cmd("HSET")
                        .arg(self.job_key(&jid))
                        .arg("status")
                        .arg("pending")
                        .arg("attempts")
                        .arg(0)
                        .arg("entry")
                        .arg(entry)
                        .query::<i64>(c)
                })?;
                with(&self.conn, "PERSIST", |c| {
                    redis::cmd("PERSIST")
                        .arg(self.job_key(&jid))
                        .query::<i64>(c)
                })?;
                with(&self.conn, "HINCRBY", |c| {
                    redis::cmd("HINCRBY")
                        .arg(self.key(&q, "stats"))
                        .arg("pending")
                        .arg(1)
                        .query::<i64>(c)
                })?;
                count += 1;
            }
        }
        Ok(count)
    }

    fn forget(&self, _lua: &Lua, id: &JobId) -> LuaResult<bool> {
        let jid = id.text();
        for q in self.queues()? {
            let removed: i64 = with(&self.conn, "ZREM", |c| {
                redis::cmd("ZREM")
                    .arg(self.key(&q, "failed"))
                    .arg(&jid)
                    .query(c)
            })?;
            if removed > 0 {
                with(&self.conn, "DEL", |c| {
                    redis::cmd("DEL").arg(self.job_key(&jid)).query::<i64>(c)
                })?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn flush(&self, lua: &Lua) -> LuaResult<usize> {
        let all = self.failed(lua, 100_000)?;
        let mut n = 0;
        for s in all {
            if self.forget(lua, &s.id)? {
                n += 1;
            }
        }
        Ok(n)
    }

    fn prune(&self, _lua: &Lua, done_before: i64, failed_before: i64) -> LuaResult<usize> {
        let mut n = 0;
        for q in self.queues()? {
            for (kind, cutoff) in [("done", done_before), ("failed", failed_before)] {
                let ids: Vec<String> = with(&self.conn, "ZRANGEBYSCORE", |c| {
                    redis::cmd("ZRANGEBYSCORE")
                        .arg(self.key(&q, kind))
                        .arg("-inf")
                        .arg(cutoff)
                        .query(c)
                })?;
                for id in ids {
                    with(&self.conn, "ZREM", |c| {
                        redis::cmd("ZREM")
                            .arg(self.key(&q, kind))
                            .arg(&id)
                            .query::<i64>(c)
                    })?;
                    with(&self.conn, "DEL", |c| {
                        redis::cmd("DEL").arg(self.job_key(&id)).query::<i64>(c)
                    })?;
                    n += 1;
                }
            }
        }
        Ok(n)
    }

    fn set_paused(&self, _lua: &Lua, queue: &str, paused: bool) -> LuaResult<()> {
        let cmd = if paused { "SADD" } else { "SREM" };
        with(&self.conn, "pause", |c| {
            redis::cmd(cmd)
                .arg(format!("{}:paused", self.prefix))
                .arg(queue)
                .query::<i64>(c)
        })?;
        Ok(())
    }

    #[cfg(test)]
    fn reset_for_tests(&self, _lua: &Lua) -> LuaResult<()> {
        self.reset_keys()
    }

    fn paused(&self, _lua: &Lua) -> LuaResult<Vec<String>> {
        let mut v: Vec<String> = with(&self.conn, "SMEMBERS", |c| {
            redis::cmd("SMEMBERS")
                .arg(format!("{}:paused", self.prefix))
                .query(c)
        })?;
        v.sort();
        Ok(v)
    }
}

impl RedisDriver {
    #[cfg(test)]
    pub fn reset_keys(&self) -> LuaResult<()> {
        let keys: Vec<String> = with(&self.conn, "KEYS", |c| {
            redis::cmd("KEYS")
                .arg(format!("{}:*", self.prefix))
                .query(c)
        })?;
        for k in keys {
            with(&self.conn, "DEL", |c| {
                redis::cmd("DEL").arg(&k).query::<i64>(c)
            })?;
        }
        self.ready
            .lock()
            .map_err(|_| rt("reset", "lock poisoned"))?
            .clear();
        Ok(())
    }

    fn release_with(
        &self,
        _lua: &Lua,
        job: &Job,
        delay_secs: u64,
        error: &str,
        uncount: bool,
    ) -> LuaResult<()> {
        let script = Script::new(scripts::RELEASE);
        self.finish_script(
            &script,
            job,
            &[
                self.key(&job.queue, "stream"),
                self.key(&job.queue, "stats"),
                self.key(&job.queue, "delayed"),
            ],
            &[
                (now_ms() + (delay_secs as i64) * 1000).to_string(),
                error.to_string(),
                GROUP.to_string(),
                Self::id_text(job)?,
                if uncount { "1" } else { "0" }.to_string(),
            ],
        )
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
