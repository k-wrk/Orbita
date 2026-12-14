//! The `sqs` driver: Amazon SQS (or a compatible service) over its JSON protocol, signed with
//! SigV4. No AWS SDK.
//!
//! One SQS queue per Orbita queue, named `<prefix><queue>`, and `<prefix><queue>-failed` for jobs
//! that ran out of tries. SQS holds what a broker should hold and nothing more, so:
//!
//! * a delay is at most 15 minutes (SQS's `DelaySeconds`); a longer one is an error;
//! * `attempts` is SQS's receive count, kept across a retry by `ChangeMessageVisibility`;
//! * the lease is the message's visibility timeout; a late `DeleteMessage` is not refused by SQS;
//! * there is no per-job status, no pause and no prune: unique jobs, overlap locks and rate limits
//!   use the store configured in `[queue] store`.
//!
//! Credentials come from `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` and (optionally)
//! `AWS_SESSION_TOKEN`, never from `config.toml`.

use std::collections::HashMap;
use std::sync::Mutex;

use mlua::{Lua, Result as LuaResult};
use serde_json::{Value as Json, json};

use super::driver::{Capabilities, Driver, JobStatus, PushOutcome, QueueStats};
use super::http_bridge::Bridge;
use super::job::{Job, JobId, now_ms};
use crate::runtime::context::hmac_sha256;
use crate::runtime::storage::{sha256_hex, utc_amz_timestamps};

/// SQS refuses a `DelaySeconds` above this.
const MAX_DELAY: u64 = 900;
/// Visibility timeouts above this are refused (12 hours).
const MAX_VISIBILITY: u64 = 43_200;

fn rt(what: &str, e: impl std::fmt::Display) -> mlua::Error {
    mlua::Error::RuntimeError(format!("ob:queue sqs {what}: {e}"))
}

pub struct SqsConfig {
    pub region: String,
    /// Empty = the AWS endpoint of the region.
    pub endpoint: String,
    pub prefix: String,
}

pub struct SqsDriver {
    bridge: Bridge,
    http: reqwest::Client,
    cfg: SqsConfig,
    access_key: String,
    secret_key: String,
    session_token: Option<String>,
    urls: Mutex<HashMap<String, String>>,
}

fn is_local(endpoint: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(endpoint) else {
        return false;
    };
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let host = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    host == "localhost" || host == "127.0.0.1" || host == "::1" || host.ends_with(".localhost")
}

impl SqsDriver {
    pub fn open(cfg: SqsConfig) -> LuaResult<Self> {
        let region = if cfg.region.is_empty() {
            std::env::var("AWS_REGION")
                .or_else(|_| std::env::var("AWS_DEFAULT_REGION"))
                .unwrap_or_else(|_| "us-east-1".into())
        } else {
            cfg.region.clone()
        };
        if cfg.endpoint.to_ascii_lowercase().starts_with("http://") && !is_local(&cfg.endpoint) {
            return Err(rt(
                "endpoint",
                "a plain http:// endpoint is only allowed on localhost: the signature would travel in clear text",
            ));
        }
        let (access_key, secret_key) = match (
            std::env::var("AWS_ACCESS_KEY_ID"),
            std::env::var("AWS_SECRET_ACCESS_KEY"),
        ) {
            (Ok(a), Ok(s)) => (a, s),
            _ if !cfg.endpoint.is_empty() && is_local(&cfg.endpoint) => {
                ("local".into(), "local".into())
            }
            _ => {
                return Err(rt(
                    "credentials",
                    "set AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY in the environment",
                ));
            }
        };
        let bridge = Bridge::new().map_err(|e| rt("runtime", e))?;
        let http = {
            let _guard = bridge.handle().enter();
            reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(30))
                .build()
                .map_err(|e| rt("http client", e))?
        };
        Ok(Self {
            bridge,
            http,
            cfg: SqsConfig { region, ..cfg },
            access_key,
            secret_key,
            session_token: std::env::var("AWS_SESSION_TOKEN").ok(),
            urls: Mutex::new(HashMap::new()),
        })
    }

    fn endpoint(&self) -> String {
        if self.cfg.endpoint.is_empty() {
            format!("https://sqs.{}.amazonaws.com", self.cfg.region)
        } else {
            self.cfg.endpoint.trim_end_matches('/').to_string()
        }
    }

    /// One SQS call. Returns the parsed JSON reply, or `(error type, message)`.
    fn call(&self, op: &str, body: &Json) -> Result<Json, (String, String)> {
        let endpoint = self.endpoint();
        let host = endpoint
            .split("://")
            .nth(1)
            .unwrap_or(&endpoint)
            .to_string();
        let payload = body.to_string();
        let (amz_date, date_stamp) = utc_amz_timestamps();
        let target = format!("AmazonSQS.{op}");
        let content_type = "application/x-amz-json-1.0";

        let mut canonical =
            format!("content-type:{content_type}\nhost:{host}\nx-amz-date:{amz_date}\n");
        let mut signed = String::from("content-type;host;x-amz-date");
        if let Some(t) = &self.session_token {
            canonical.push_str(&format!("x-amz-security-token:{t}\n"));
            signed.push_str(";x-amz-security-token");
        }
        canonical.push_str(&format!("x-amz-target:{target}\n"));
        signed.push_str(";x-amz-target");
        let request = format!(
            "POST\n/\n\n{canonical}\n{signed}\n{}",
            sha256_hex(payload.as_bytes())
        );
        let scope = format!("{date_stamp}/{}/sqs/aws4_request", self.cfg.region);
        let to_sign = format!(
            "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
            sha256_hex(request.as_bytes())
        );
        let k = hmac_sha256(
            format!("AWS4{}", self.secret_key).as_bytes(),
            date_stamp.as_bytes(),
        );
        let k = hmac_sha256(&k, self.cfg.region.as_bytes());
        let k = hmac_sha256(&k, b"sqs");
        let k = hmac_sha256(&k, b"aws4_request");
        let signature = hex::encode(hmac_sha256(&k, to_sign.as_bytes()));
        let authorization = format!(
            "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed}, Signature={signature}",
            self.access_key
        );

        let mut req = self
            .http
            .post(format!("{endpoint}/"))
            .header("Content-Type", content_type)
            .header("X-Amz-Date", &amz_date)
            .header("X-Amz-Target", &target)
            .header("Authorization", authorization)
            .body(payload);
        if let Some(t) = &self.session_token {
            req = req.header("X-Amz-Security-Token", t);
        }
        let reply = self.bridge.call(async move {
            let resp = req
                .send()
                .await
                .map_err(|e| ("Network".to_string(), e.to_string()))?;
            let status = resp.status();
            let text = resp
                .text()
                .await
                .map_err(|e| ("Network".to_string(), e.to_string()))?;
            Ok::<_, (String, String)>((status, text))
        })?;
        let (status, text) = reply;
        let json: Json = if text.trim().is_empty() {
            Json::Null
        } else {
            serde_json::from_str(&text).map_err(|e| ("Protocol".into(), format!("{e}: {text}")))?
        };
        if status.is_success() {
            return Ok(json);
        }
        let kind = json
            .get("__type")
            .and_then(|t| t.as_str())
            .unwrap_or("Error")
            .to_string();
        let message = json
            .get("message")
            .or_else(|| json.get("Message"))
            .and_then(|m| m.as_str())
            .unwrap_or(&text)
            .to_string();
        Err((kind, message))
    }

    fn ok(&self, op: &str, body: &Json) -> LuaResult<Json> {
        self.call(op, body)
            .map_err(|(k, m)| rt(op, format!("{k}: {m}")))
    }

    fn queue_name(&self, queue: &str, failed: bool) -> String {
        let clean: String = queue
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        let name = format!(
            "{}{clean}{}",
            self.cfg.prefix,
            if failed { "-failed" } else { "" }
        );
        name.chars().take(80).collect()
    }

    /// The URL of a queue, creating it the first time (an IAM policy without `CreateQueue`
    /// needs the queues to exist already).
    fn url(&self, queue: &str, failed: bool) -> LuaResult<String> {
        let name = self.queue_name(queue, failed);
        if let Some(u) = self
            .urls
            .lock()
            .map_err(|_| rt("urls", "lock poisoned"))?
            .get(&name)
        {
            return Ok(u.clone());
        }
        let url = match self.call("GetQueueUrl", &json!({ "QueueName": name })) {
            Ok(r) => r["QueueUrl"].as_str().unwrap_or_default().to_string(),
            Err((kind, _))
                if kind.contains("NonExistentQueue") || kind.contains("QueueDoesNotExist") =>
            {
                let r = self.ok("CreateQueue", &json!({ "QueueName": name }))?;
                r["QueueUrl"].as_str().unwrap_or_default().to_string()
            }
            Err((k, m)) => return Err(rt("GetQueueUrl", format!("{k}: {m}"))),
        };
        if url.is_empty() {
            return Err(rt("queue url", format!("no URL for queue {name}")));
        }
        self.urls
            .lock()
            .map_err(|_| rt("urls", "lock poisoned"))?
            .insert(name, url.clone());
        Ok(url)
    }

    /// The `-failed` queues to look at: `default`'s and those of every queue this process has used
    /// (SQS lists queues by prefix, but listing needs a permission many policies leave out).
    fn failed_urls(&self) -> LuaResult<Vec<String>> {
        let first = self.url("default", true)?;
        let mut urls = vec![first];
        let known = self.urls.lock().map_err(|_| rt("urls", "lock poisoned"))?;
        for (name, url) in known.iter() {
            if name.starts_with(&self.cfg.prefix)
                && name.ends_with("-failed")
                && !urls.contains(url)
            {
                urls.push(url.clone());
            }
        }
        Ok(urls)
    }

    fn send(&self, queue: &str, failed: bool, job: &Job, delay: u64) -> LuaResult<String> {
        let body = serde_json::to_string(job).map_err(|e| rt("job", e))?;
        let r = self.ok(
            "SendMessage",
            &json!({
                "QueueUrl": self.url(queue, failed)?,
                "MessageBody": body,
                "DelaySeconds": delay.min(MAX_DELAY),
            }),
        )?;
        Ok(r["MessageId"].as_str().unwrap_or_default().to_string())
    }

    fn handle(job: &Job) -> LuaResult<&str> {
        job.reservation
            .as_deref()
            .ok_or_else(|| rt("job", "has no receipt handle"))
    }
}

impl Driver for SqsDriver {
    fn name(&self) -> &str {
        "sqs"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            delay: true,
            stats: true,
            failed: true,
            leases: true,
            delay_max: Some(MAX_DELAY),
            ..Capabilities::default()
        }
    }

    fn push(&self, _lua: &Lua, job: &Job) -> LuaResult<PushOutcome> {
        let delay = ((job.available_at - now_ms()).max(0) as u64).div_ceil(1000);
        let id = self.send(&job.queue, false, job, delay)?;
        Ok(PushOutcome::Pushed(JobId::Str(id)))
    }

    fn reserve(
        &self,
        _lua: &Lua,
        queues: &[String],
        limit: usize,
        lease_secs: Option<u64>,
    ) -> LuaResult<Vec<Job>> {
        let mut out = Vec::new();
        for q in queues {
            if out.len() >= limit {
                break;
            }
            let want = (limit - out.len()).min(10);
            let r = self.ok(
                "ReceiveMessage",
                &json!({
                    "QueueUrl": self.url(q, false)?,
                    "MaxNumberOfMessages": want,
                    "WaitTimeSeconds": 0,
                    "VisibilityTimeout": lease_secs.unwrap_or(90).min(MAX_VISIBILITY),
                    "AttributeNames": ["ApproximateReceiveCount"],
                    "MessageSystemAttributeNames": ["ApproximateReceiveCount"],
                }),
            )?;
            for m in r["Messages"].as_array().into_iter().flatten() {
                let body = m["Body"].as_str().unwrap_or("{}");
                let mut job: Job = serde_json::from_str(body).map_err(|e| rt("job body", e))?;
                let received: u32 = m["Attributes"]["ApproximateReceiveCount"]
                    .as_str()
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(1);
                // `attempts` in the body is what earlier requeues carried over.
                job.attempts += received;
                job.id = Some(JobId::Str(
                    m["MessageId"].as_str().unwrap_or_default().to_string(),
                ));
                job.reservation = m["ReceiptHandle"].as_str().map(String::from);
                if job.attempts > job.tries {
                    // The worker died on the last attempt: it goes to the failed queue.
                    let mut dead = job.clone();
                    dead.attempts = job.tries;
                    self.send(&dead.queue, true, &dead, 0)?;
                    self.ok(
                        "DeleteMessage",
                        &json!({ "QueueUrl": self.url(q, false)?, "ReceiptHandle": Self::handle(&job)? }),
                    )?;
                    continue;
                }
                if lease_secs.is_none() {
                    let want = (job.timeout + 30).min(MAX_VISIBILITY);
                    if want != 90 {
                        self.ok(
                            "ChangeMessageVisibility",
                            &json!({
                                "QueueUrl": self.url(q, false)?,
                                "ReceiptHandle": Self::handle(&job)?,
                                "VisibilityTimeout": want,
                            }),
                        )?;
                    }
                }
                out.push(job);
            }
        }
        Ok(out)
    }

    fn ack(&self, _lua: &Lua, job: &Job, _result: Option<&str>) -> LuaResult<()> {
        self.ok(
            "DeleteMessage",
            &json!({ "QueueUrl": self.url(&job.queue, false)?, "ReceiptHandle": Self::handle(job)? }),
        )?;
        Ok(())
    }

    fn release(&self, _lua: &Lua, job: &Job, delay_secs: u64, _error: &str) -> LuaResult<()> {
        self.ok(
            "ChangeMessageVisibility",
            &json!({
                "QueueUrl": self.url(&job.queue, false)?,
                "ReceiptHandle": Self::handle(job)?,
                "VisibilityTimeout": delay_secs.min(MAX_VISIBILITY),
            }),
        )?;
        Ok(())
    }

    /// Back after `delay_secs` without using an attempt: a new message that carries the count.
    fn requeue(&self, _lua: &Lua, job: &Job, delay_secs: u64) -> LuaResult<()> {
        let mut again = job.clone();
        again.attempts = job.attempts.saturating_sub(1);
        again.reservation = None;
        again.id = None;
        self.send(&job.queue, false, &again, delay_secs.min(MAX_DELAY))?;
        self.ack(_lua, job, None)
    }

    fn fail(&self, lua: &Lua, job: &Job, error: &str) -> LuaResult<()> {
        let mut dead = job.clone();
        dead.reservation = None;
        dead.context = Some(
            json!({ "error": error, "failed_at": now_ms(), "request": job.context }).to_string(),
        );
        self.send(&job.queue, true, &dead, 0)?;
        self.ack(lua, job, None)
    }

    fn stats(&self, _lua: &Lua, queue: Option<&str>) -> LuaResult<QueueStats> {
        let q = queue.unwrap_or("default");
        let attrs = |url: String| -> LuaResult<Json> {
            self.ok(
                "GetQueueAttributes",
                &json!({ "QueueUrl": url, "AttributeNames": [
                    "ApproximateNumberOfMessages",
                    "ApproximateNumberOfMessagesNotVisible",
                    "ApproximateNumberOfMessagesDelayed"] }),
            )
        };
        let n = |a: &Json, k: &str| -> i64 {
            a["Attributes"][k]
                .as_str()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0)
        };
        let main = attrs(self.url(q, false)?)?;
        let dead = attrs(self.url(q, true)?)?;
        Ok(QueueStats {
            pending: n(&main, "ApproximateNumberOfMessages")
                + n(&main, "ApproximateNumberOfMessagesDelayed"),
            running: n(&main, "ApproximateNumberOfMessagesNotVisible"),
            done: 0,
            failed: n(&dead, "ApproximateNumberOfMessages"),
            oldest_age: 0,
        })
    }

    fn status(&self, _lua: &Lua, _id: &JobId) -> LuaResult<Option<JobStatus>> {
        Err(super::driver::unsupported(
            "sqs",
            "queue.status (SQS keeps no record of a job; use the database or redis driver)",
        ))
    }

    fn failed(&self, _lua: &Lua, limit: usize) -> LuaResult<Vec<JobStatus>> {
        let mut out = Vec::new();
        for url in self.failed_urls()? {
            let want = limit.saturating_sub(out.len());
            if want == 0 {
                break;
            }
            let r = self.ok(
                "ReceiveMessage",
                &json!({
                    "QueueUrl": url,
                    "MaxNumberOfMessages": want.clamp(1, 10),
                    "VisibilityTimeout": 0,
                    "WaitTimeSeconds": 0,
                }),
            )?;
            for m in r["Messages"].as_array().into_iter().flatten() {
                let Ok(job) = serde_json::from_str::<Job>(m["Body"].as_str().unwrap_or("{}"))
                else {
                    continue;
                };
                let err = job
                    .context
                    .as_deref()
                    .and_then(|c| serde_json::from_str::<Json>(c).ok())
                    .and_then(|c| c["error"].as_str().map(String::from));
                out.push(JobStatus {
                    id: JobId::Str(m["MessageId"].as_str().unwrap_or_default().to_string()),
                    name: job.name,
                    queue: job.queue,
                    status: "failed".into(),
                    attempts: job.tries,
                    tries: job.tries,
                    created_at: job.created_at,
                    started_at: None,
                    finished_at: None,
                    last_error: err,
                    result: None,
                });
            }
        }
        Ok(out)
    }

    /// `retry all`: moves every failed job back to its queue.
    fn retry(&self, _lua: &Lua, id: Option<&JobId>) -> LuaResult<usize> {
        if id.is_some() {
            return Err(super::driver::unsupported(
                "sqs",
                "retrying one job (use `retry all`)",
            ));
        }
        let mut moved = 0;
        for url in self.failed_urls()? {
            loop {
                let r = self.ok(
                "ReceiveMessage",
                &json!({ "QueueUrl": url, "MaxNumberOfMessages": 10, "VisibilityTimeout": 60, "WaitTimeSeconds": 0 }),
            )?;
                let messages = r["Messages"].as_array().cloned().unwrap_or_default();
                if messages.is_empty() {
                    break;
                }
                for m in messages {
                    if let Ok(mut job) =
                        serde_json::from_str::<Job>(m["Body"].as_str().unwrap_or("{}"))
                    {
                        job.attempts = 0;
                        job.reservation = None;
                        self.send(&job.queue, false, &job, 0)?;
                        moved += 1;
                    }
                    self.ok(
                        "DeleteMessage",
                        &json!({ "QueueUrl": url, "ReceiptHandle": m["ReceiptHandle"] }),
                    )?;
                }
            }
        }
        Ok(moved)
    }

    fn flush(&self, _lua: &Lua) -> LuaResult<usize> {
        let mut removed = 0;
        for url in self.failed_urls()? {
            let left = self.ok(
                "GetQueueAttributes",
                &json!({ "QueueUrl": url, "AttributeNames": ["ApproximateNumberOfMessages"] }),
            )?;
            removed += left["Attributes"]["ApproximateNumberOfMessages"]
                .as_str()
                .and_then(|n| n.parse::<usize>().ok())
                .unwrap_or(0);
            self.ok("PurgeQueue", &json!({ "QueueUrl": url }))?;
        }
        Ok(removed)
    }

    #[cfg(test)]
    fn reset_for_tests(&self, _lua: &Lua) -> LuaResult<()> {
        for q in ["default", "high", "low"] {
            for failed in [false, true] {
                self.ok("PurgeQueue", &json!({ "QueueUrl": self.url(q, failed)? }))?;
            }
        }
        Ok(())
    }
}
