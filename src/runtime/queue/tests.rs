use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::permissions::Permissions;
use crate::runtime::OrbRuntime;
use crate::runtime::db::open_access;

use super::database::DatabaseDriver;
use super::driver::{Driver, PushOutcome};
use super::job::{Job, now_ms};

/// A fresh project directory whose `[database]` is a SQLite file inside it.
fn project(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "orbita-queue-{tag}-{}-{}",
        std::process::id(),
        crate::runtime::request_id::generate()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("app.db");
    std::fs::write(
        dir.join("config.toml"),
        format!("[database]\npath = \"{}\"\n", db.display()),
    )
    .unwrap();
    dir
}

/// Runs `src` against every backend that can be reached: the SQLite database, and Redis when
/// `ORBITA_TEST_REDIS_URL` is set.
async fn run_each(tag: &str, src: &str) {
    run_in(&project(tag), src).await;
    if let Ok(url) = std::env::var("ORBITA_TEST_REDIS_URL") {
        let dir = project(&format!("{tag}-redis"));
        let config = std::fs::read_to_string(dir.join("config.toml")).unwrap();
        std::fs::write(
            dir.join("config.toml"),
            format!(
                "{config}\n[queue]\ndriver = \"redis\"\nredis_url = \"{url}\"\nprefix = \"orbita_t_{}\"\n",
                crate::runtime::request_id::generate()
            ),
        )
        .unwrap();
        run_in(&dir, src).await;
    }
}

/// [`run_each`], and also on RabbitMQ when `ORBITA_TEST_AMQP_URL` is set.
async fn run_each_with_rabbit(tag: &str, src: &str) {
    run_each(tag, src).await;
    if let Ok(url) = std::env::var("ORBITA_TEST_AMQP_URL") {
        let dir = project(&format!("{tag}-amqp"));
        let config = std::fs::read_to_string(dir.join("config.toml")).unwrap();
        std::fs::write(
            dir.join("config.toml"),
            format!(
                "{config}\n[queue]\ndriver = \"rabbitmq\"\nstore = \"database\"\namqp_url = \"{url}\"\nprefix = \"orbita-t-{}\"\n",
                crate::runtime::request_id::generate()
            ),
        )
        .unwrap();
        run_in(&dir, src).await;
    }
}

/// [`run_each`], and also on SQS (the in-process stand-in) with the locks in the database.
async fn run_each_with_sqs(tag: &str, src: &str) {
    run_each_with_rabbit(tag, src).await;
    let mock = super::sqs_mock::MockSqs::start();
    let dir = project(&format!("{tag}-sqs"));
    let config = std::fs::read_to_string(dir.join("config.toml")).unwrap();
    std::fs::write(
        dir.join("config.toml"),
        format!(
            "{config}\n[queue]\ndriver = \"sqs\"\nstore = \"database\"\nsqs_endpoint = \"{}\"\nprefix = \"t-\"\n",
            mock.endpoint
        ),
    )
    .unwrap();
    run_in(&dir, src).await;
}

async fn run_in(dir: &Path, src: &str) {
    let rt = OrbRuntime::new(dir.to_path_buf(), Permissions::allow_all(), None, vec![]).unwrap();
    rt.eval_source(src, "@queue_test").await.unwrap();
}

fn job(name: &str, payload: &str) -> Job {
    Job {
        id: None,
        name: name.into(),
        queue: "default".into(),
        payload: payload.into(),
        attempts: 0,
        tries: 3,
        backoff: vec![],
        timeout: 60,
        available_at: now_ms(),
        unique_key: None,
        unique_for: None,
        chain: None,
        on_failure: None,
        context: None,
        created_at: now_ms(),
        reservation: None,
    }
}

fn driver_at(dir: &Path) -> Arc<dyn Driver> {
    driver_for(dir.join("app.db").to_str().unwrap())
}

fn driver_for(target: &str) -> Arc<dyn Driver> {
    Arc::new(DatabaseDriver::open(open_access(target, &Permissions::allow_all()).unwrap()).unwrap())
}

#[tokio::test]
async fn the_0_9_5_api_still_works() {
    let dir = project("legacy");
    run_in(
        &dir,
        r#"
        local queue = require("ob:queue")
        local q = queue.open(":memory:")
        local id1 = q:push("send_email", { to = "ana@orbita.dev" })
        local id2 = q:push("fail_job", { x = 1 }, { max_retries = 0 })
        assert(id1 >= 1 and id2 > id1)
        local sent = 0
        local processed = q:process_once({
            send_email = function(payload) assert(payload.to == "ana@orbita.dev"); sent = sent + 1 end,
            fail_job = function() error("boom") end,
        })
        assert(processed == 1 and sent == 1)
        local st = q:stats()
        assert(st.done == 1 and st.failed == 1 and st.pending == 0)
    "#,
    )
    .await;
}

#[tokio::test]
async fn define_dispatch_drain_and_status_with_a_result() {
    run_each(
        "define",
        r#"
        local queue = require("ob:queue")
        local seen = {}
        queue.define("greet", { queue = "mailers", tries = 2 }, function(payload, job)
            seen[#seen + 1] = payload.name .. ":" .. job.attempt .. "/" .. job.tries
            return { greeted = payload.name }
        end)
        local id = queue.dispatch("greet", { name = "ana" })
        assert(queue.stats("mailers").pending == 1)
        assert(queue.stats("default").pending == 0)
        assert(queue.drain({ queue = "mailers" }) == 1)
        assert(seen[1] == "ana:1/2", seen[1])
        local st = queue.status(id)
        assert(st.status == "done" and st.attempts == 1 and st.result.greeted == "ana")
    "#,
    )
    .await;
}

#[tokio::test]
async fn a_failing_job_is_retried_after_its_backoff_then_failed_with_the_error() {
    run_each(
        "retry",
        r#"
        local queue = require("ob:queue")
        local calls = 0
        queue.define("flaky", { tries = 2, backoff = { 3600 } }, function() calls = calls + 1; error("nope") end)
        local id = queue.dispatch("flaky", {})
        assert(queue.drain() == 1)            -- first attempt fails, retry is an hour away
        assert(queue.drain() == 0)            -- not ready yet
        assert(queue.stats().pending == 1)
        local st = queue.status(id)
        assert(st.status == "pending" and st.last_error:find("nope"))

        queue.define("once", { tries = 1 }, function() error("final") end)
        local id2 = queue.dispatch("once", {})
        assert(queue.drain() == 1)
        local s2 = queue.status(id2)
        assert(s2.status == "failed" and s2.last_error:find("final"))
        assert(queue.stats().failed == 1)
    "#,
    )
    .await;
}

#[tokio::test]
async fn delay_and_payload_rules() {
    run_each(
        "delay",
        r#"
        local queue = require("ob:queue")
        queue.define("later", function() end)
        queue.dispatch("later", {}, { delay = "10m" })
        assert(queue.drain() == 0 and queue.stats().pending == 1)
        local ok, err = pcall(queue.dispatch, "later", { f = function() end })
        assert(not ok and tostring(err):find("plain data"), tostring(err))
    "#,
    )
    .await;
}

#[tokio::test]
async fn a_job_dispatched_in_a_rolled_back_transaction_never_exists() {
    run_each(
        "tx",
        r#"
        local queue = require("ob:queue")
        local db = require("ob:db").default()
        db:exec("CREATE TABLE orders (id INTEGER PRIMARY KEY, n INTEGER)")
        queue.define("receipt", function() end)
        queue.stats() -- opens the queue tables on the shared connection

        local ok = pcall(function()
            db:transaction(function()
                db:exec("INSERT INTO orders (n) VALUES (1)")
                queue.dispatch("receipt", { order = 1 })
                error("payment failed")
            end)
        end)
        assert(not ok)
        assert(queue.stats().pending == 0)
        assert(#db:query("SELECT * FROM orders") == 0)

        db:transaction(function()
            db:exec("INSERT INTO orders (n) VALUES (2)")
            queue.dispatch("receipt", { order = 2 })
        end)
        assert(queue.stats().pending == 1)
        assert(#db:query("SELECT * FROM orders") == 1)
    "#,
    )
    .await;
}

#[tokio::test]
async fn fake_records_dispatches_and_the_helpers_check_them() {
    let dir = project("fake");
    run_in(
        &dir,
        r#"
        local queue = require("ob:queue")
        queue.fake()
        queue.assert_nothing_pushed()
        queue.dispatch("welcome", { user_id = 42 })
        queue.dispatch("welcome", { user_id = 43 })
        queue.assert_pushed("welcome", 2)
        queue.assert_pushed("welcome", function(p) return p.user_id == 42 end)
        queue.assert_not_pushed("welcome", function(p) return p.user_id == 99 end)
        queue.assert_not_pushed("other")
        assert(#queue.pushed("welcome") == 2)
        assert(not pcall(queue.assert_nothing_pushed))
        queue.restore()
    "#,
    )
    .await;
}

/// The rules every driver must obey, run against a fresh driver from `make`.
///
/// `strict` drivers refuse the acknowledgement of a worker that lost its lease; SQS and RabbitMQ
/// leave that to the broker, which does not. `exact_stats` drivers can tell a delayed job from a
/// running one. `leases` drivers redeliver a job on a timer.
fn conformance(
    make: impl Fn() -> Arc<dyn Driver> + Send + Sync + 'static,
    strict: bool,
    exact_stats: bool,
    leases: bool,
) {
    let make = Arc::new(make);
    let first = make();
    let lua = mlua::Lua::new();
    first
        .reset_for_tests(&lua)
        .expect("start from an empty queue");
    for i in 0..120 {
        let PushOutcome::Pushed(_) = first.push(&lua, &job("count", &format!("{i}"))).unwrap()
        else {
            panic!("duplicate");
        };
    }

    // 1. A job is never handed to two workers.
    let claimed: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
    let mut threads = Vec::new();
    for _ in 0..4 {
        let make = make.clone();
        let claimed = claimed.clone();
        threads.push(std::thread::spawn(move || {
            let d = make();
            let lua = mlua::Lua::new();
            loop {
                let jobs = d
                    .reserve(&lua, &["default".to_string()], 5, Some(60))
                    .expect("reserve");
                if jobs.is_empty() {
                    break;
                }
                for j in jobs {
                    d.ack(&lua, &j, None).expect("ack");
                    if let Some(id) = &j.id {
                        claimed.lock().unwrap().push(id.text());
                    }
                }
            }
        }));
    }
    for t in threads {
        t.join().unwrap();
    }
    let mut ids = claimed.lock().unwrap().clone();
    assert_eq!(ids.len(), 120, "every job ran");
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 120, "no job ran twice");

    let q = ["default".to_string()];
    // Brokers without a lease (RabbitMQ) redeliver when the channel closes, not on a timer.
    if leases {
        // 2. A job whose worker died is delivered again after the lease; the late ack is refused.
        first.reset_for_tests(&lua).unwrap();
        first.push(&lua, &job("x", "1")).unwrap();
        let one = first.reserve(&lua, &q, 1, Some(0)).unwrap(); // a lease that is over at once
        assert_eq!(one.len(), 1);
        std::thread::sleep(std::time::Duration::from_millis(5));
        let two = first.reserve(&lua, &q, 1, Some(60)).unwrap();
        assert_eq!(two.len(), 1, "redelivered");
        assert_eq!(two[0].attempts, 2);
        if strict {
            assert!(first.ack(&lua, &one[0], None).is_err(), "late ack refused");
        }
        first.ack(&lua, &two[0], None).unwrap();

        // 3. A job that dies on its last attempt is failed, never delivered again.
        first.reset_for_tests(&lua).unwrap();
        let mut last = job("x", "1");
        last.tries = 1;
        first.push(&lua, &last).unwrap();
        assert_eq!(first.reserve(&lua, &q, 1, Some(0)).unwrap().len(), 1);
        std::thread::sleep(std::time::Duration::from_millis(5));
        assert!(first.reserve(&lua, &q, 1, Some(60)).unwrap().is_empty());
        let st = first.stats(&lua, None).unwrap();
        assert_eq!((st.failed, st.running), (1, 0));
    }

    // 4. A released job waits for its delay.
    first.reset_for_tests(&lua).unwrap();
    first.push(&lua, &job("x", "1")).unwrap();
    let j = first.reserve(&lua, &q, 1, Some(60)).unwrap().remove(0);
    first.release(&lua, &j, 3600, "later").unwrap();
    assert!(first.reserve(&lua, &q, 1, Some(60)).unwrap().is_empty());
    if exact_stats {
        assert_eq!(first.stats(&lua, None).unwrap().pending, 1);
    }

    // 5. Queues are served in the order the caller names them.
    first.reset_for_tests(&lua).unwrap();
    let mut low = job("low", "1");
    low.queue = "low".into();
    first.push(&lua, &low).unwrap();
    let mut high = job("high", "1");
    high.queue = "high".into();
    first.push(&lua, &high).unwrap();
    let got = first
        .reserve(&lua, &["high".to_string(), "low".to_string()], 1, Some(60))
        .unwrap();
    assert_eq!(got[0].name, "high");
    first.reset_for_tests(&lua).unwrap();
}

/// `ORBITA_TEST_REDIS_URL=redis://127.0.0.1:6379/ cargo test`
#[test]
fn redis_obeys_the_driver_rules() {
    let Ok(url) = std::env::var("ORBITA_TEST_REDIS_URL") else {
        return;
    };
    conformance(
        move || {
            Arc::new(
                super::redis_driver::RedisDriver::open(&url, "orbita_test", 3600, 3600).unwrap(),
            )
        },
        true,
        true,
        true,
    );
}

fn sqs_at(endpoint: &str) -> Arc<dyn Driver> {
    Arc::new(
        super::sqs::SqsDriver::open(super::sqs::SqsConfig {
            region: "us-east-1".into(),
            endpoint: endpoint.into(),
            prefix: "orbita-test-".into(),
        })
        .unwrap(),
    )
}

/// SQS's JSON protocol against the in-process stand-in (`sqs_mock`).
#[test]
fn sqs_obeys_the_driver_rules_against_the_stand_in() {
    let mock = super::sqs_mock::MockSqs::start();
    let endpoint = mock.endpoint.clone();
    conformance(move || sqs_at(&endpoint), false, false, true);
}

/// `ORBITA_TEST_SQS_ENDPOINT=http://127.0.0.1:9324 cargo test` runs the same rules against a
/// real SQS-compatible service.
#[test]
fn sqs_obeys_the_driver_rules_against_a_real_service() {
    let Ok(endpoint) = std::env::var("ORBITA_TEST_SQS_ENDPOINT") else {
        return;
    };
    conformance(move || sqs_at(&endpoint), false, false, true);
}

/// `ORBITA_TEST_AMQP_URL=amqp://guest:guest@127.0.0.1:5672/%2f cargo test`
#[test]
fn rabbitmq_obeys_the_driver_rules() {
    let Ok(url) = std::env::var("ORBITA_TEST_AMQP_URL") else {
        return;
    };
    conformance(
        move || Arc::new(super::rabbitmq::RabbitDriver::open(&url, "orbita-test.").unwrap()),
        false,
        false,
        false,
    );
}

#[test]
fn sqlite_obeys_the_database_driver_rules() {
    let dir = project("conformance");
    conformance(move || driver_at(&dir), true, true, true);
}

/// `ORBITA_TEST_PG_URL=postgres://user@127.0.0.1:5432/orbita_test cargo test`
#[test]
fn postgres_obeys_the_database_driver_rules() {
    let Ok(url) = std::env::var("ORBITA_TEST_PG_URL") else {
        return;
    };
    conformance(move || driver_for(&url), true, true, true);
}

/// `ORBITA_TEST_MYSQL_URL=mysql://root@127.0.0.1:3306/orbita_test cargo test`
#[test]
fn mysql_obeys_the_database_driver_rules() {
    let Ok(url) = std::env::var("ORBITA_TEST_MYSQL_URL") else {
        return;
    };
    conformance(move || driver_for(&url), true, true, true);
}

#[tokio::test]
async fn the_sync_driver_runs_the_job_inside_dispatch() {
    let dir = project("sync");
    std::fs::write(dir.join("config.toml"), "[queue]\ndriver = \"sync\"\n").unwrap();
    run_in(
        &dir,
        r#"
        local queue = require("ob:queue")
        local got
        queue.define("hello", function(p, job) got = p.name .. job.attempt end)
        queue.dispatch("hello", { name = "x" })
        assert(got == "x1", tostring(got))
        queue.define("bad", function() error("sync failure") end)
        local ok, err = pcall(queue.dispatch, "bad", {})
        assert(not ok and tostring(err):find("sync failure"))
    "#,
    )
    .await;
}

#[tokio::test]
async fn a_unique_job_is_queued_once_until_it_finishes() {
    run_each_with_sqs(
        "unique",
        r#"
        local queue = require("ob:queue")
        local db = require("ob:db").default()
        local ran = 0
        queue.define("report", function() ran = ran + 1 end)
        local first = queue.dispatch("report", {}, { unique_key = "daily" })
        assert(first ~= nil)
        assert(queue.dispatch("report", {}, { unique_key = "daily" }) == nil, "second one is a duplicate")
        assert(queue.dispatch("report", {}, { unique_key = "other" }) ~= nil)
        assert(queue.drain() == 2 and ran == 2)
        assert(queue.dispatch("report", {}, { unique_key = "daily" }) ~= nil, "free again once it finished")

        -- a lock taken inside a rolled back transaction is rolled back with it
        queue.drain()
        pcall(function()
            db:transaction(function()
                assert(queue.dispatch("report", {}, { unique_key = "tx" }) ~= nil)
                error("rollback")
            end)
        end)
        assert(queue.dispatch("report", {}, { unique_key = "tx" }) ~= nil)
    "#,
    )
    .await;
}

#[tokio::test]
async fn a_chain_runs_in_order_and_stops_at_the_first_failure() {
    run_each_with_sqs(
        "chain",
        r#"
        local queue = require("ob:queue")
        local seen = {}
        queue.define("a", function(p) seen[#seen + 1] = "a" .. p.n end)
        queue.define("b", function(p) seen[#seen + 1] = "b" .. p.n end)
        queue.define("c", function(p) seen[#seen + 1] = "c" .. p.n end)
        queue.chain({ { "a", { n = 1 } }, { "b", { n = 2 } }, { "c", { n = 3 } } })
        assert(queue.stats().pending == 1, "only the first is queued")
        queue.drain()
        assert(table.concat(seen, ",") == "a1,b2,c3", table.concat(seen, ","))

        seen = {}
        local notified
        queue.define("bad", { tries = 1 }, function() error("step failed") end)
        queue.define("notify", function(p) notified = p end)
        queue.chain({ { "a", { n = 1 } }, { "bad", {} }, { "c", { n = 3 } } }, { on_failure = "notify" })
        queue.drain()
        assert(table.concat(seen, ",") == "a1", "c never ran")
        assert(notified and notified.job == "bad" and notified.error:find("step failed"))
    "#,
    )
    .await;
}

#[tokio::test]
async fn rate_limit_and_overlap_middleware_put_jobs_back_without_a_failure() {
    run_each(
        "middleware",
        r#"
        local queue = require("ob:queue")
        local ran = 0
        queue.define("limited", {
            tries = 1,
            middleware = { queue.middleware.rate_limit("api", { max = 2, per = 3600 }) },
        }, function() ran = ran + 1 end)
        for _ = 1, 4 do queue.dispatch("limited", {}) end
        queue.drain()
        assert(ran == 2, "ran " .. ran)
        local st = queue.stats()
        assert(st.pending == 2 and st.failed == 0, "the other two wait, they did not fail")

        -- Two jobs for the same user never run together.
        local order = {}
        queue.define("sync_user", {
            tries = 1,
            middleware = { queue.middleware.without_overlapping("user:{id}", { release = 3600 }) },
        }, function(p)
            order[#order + 1] = "start" .. p.n
            if p.n == 1 then queue.drain() end -- while job 1 runs, job 2 is picked up and refused
            order[#order + 1] = "end" .. p.n
        end)
        queue.dispatch("sync_user", { id = 7, n = 1 })
        queue.dispatch("sync_user", { id = 7, n = 2 })
        queue.drain({ queue = "default" })
        assert(table.concat(order, ",") == "start1,end1", table.concat(order, ","))
    "#,
    )
    .await;
}

#[tokio::test]
async fn a_schedule_dispatches_once_per_tick_even_with_two_workers() {
    run_each_with_sqs(
        "schedule",
        r#"
        local queue = require("ob:queue")
        local runs = 0
        queue.define("tick", function() runs = runs + 1 end)
        queue.schedule("tick", { every = "1h" })
        queue.work({ stop_when_empty = true, sleep_ms = 10 })
        queue.work({ stop_when_empty = true, sleep_ms = 10 })
        assert(runs == 1, "ran " .. runs)
    "#,
    )
    .await;
}

#[tokio::test]
async fn sqs_refuses_a_delay_longer_than_fifteen_minutes_and_names_the_limit() {
    let mock = super::sqs_mock::MockSqs::start();
    let dir = project("sqs-limit");
    std::fs::write(
        dir.join("config.toml"),
        format!(
            "[queue]\ndriver = \"sqs\"\nsqs_endpoint = \"{}\"\nprefix = \"t-\"\n",
            mock.endpoint
        ),
    )
    .unwrap();
    run_in(
        &dir,
        r#"
        local queue = require("ob:queue")
        assert(queue.dispatch("x", {}, { delay = "10m" }) ~= nil)
        local ok, err = pcall(queue.dispatch, "x", {}, { delay = "1h" })
        assert(not ok and tostring(err):find("more than 900 seconds"), tostring(err))
        local ok2, err2 = pcall(queue.dispatch, "x", {}, { unique_key = "k" })
        assert(not ok2 and tostring(err2):find("store"), tostring(err2))
    "#,
    )
    .await;
}

/// A driver written in Lua (kept in memory), named in `[queue] driver_module`.
const MEMORY_DRIVER: &str = r#"
local queue = require("ob:queue")
local jobs, nextid = {}, 0
queue.register_driver("memory", {
    capabilities = { delay = true, stats = true, leases = false },
    push = function(job)
        nextid = nextid + 1
        jobs[nextid] = { body = job.body, name = job.name, queue = job.queue, at = job.available_at,
                         state = "ready", attempts = job.attempts, error = nil }
        return nextid
    end,
    reserve = function(queues, limit, lease)
        local out, now = {}, os.time() * 1000 + 1000 -- os.time has whole seconds
        for id, j in pairs(jobs) do
            if #out < limit and j.state == "ready" and j.at <= now then
                for _, q in ipairs(queues) do
                    if q == j.queue then
                        j.state, j.attempts = "running", j.attempts + 1
                        out[#out + 1] = { body = j.body, receipt = tostring(id), attempts = j.attempts }
                        break
                    end
                end
            end
        end
        return out
    end,
    ack = function(receipt) jobs[tonumber(receipt)] = nil end,
    release = function(receipt, delay, err)
        local j = jobs[tonumber(receipt)]
        j.state, j.at, j.error = "ready", os.time() * 1000 + delay * 1000, err
    end,
    fail = function(receipt, err)
        local j = jobs[tonumber(receipt)]
        j.state, j.error = "failed", err
    end,
    stats = function(q)
        local s = { pending = 0, running = 0, done = 0, failed = 0 }
        for _, j in pairs(jobs) do
            if j.queue == q then
                local k = ({ ready = "pending", running = "running", failed = "failed" })[j.state]
                s[k] = s[k] + 1
            end
        end
        return s
    end,
})
"#;

#[tokio::test]
async fn a_driver_written_in_lua_runs_jobs_like_any_other() {
    let dir = project("lua-driver");
    std::fs::write(dir.join("memdriver.lua"), MEMORY_DRIVER).unwrap();
    std::fs::write(
        dir.join("config.toml"),
        "[queue]\ndriver = \"memory\"\ndriver_module = \"memdriver\"\n",
    )
    .unwrap();
    run_in(
        &dir,
        r#"
        local queue = require("ob:queue")
        local ran = {}
        queue.define("hello", { tries = 2, backoff = "1s" }, function(p) ran[#ran + 1] = p.n end)
        queue.define("boom", { tries = 1 }, function() error("nope") end)
        queue.dispatch("hello", { n = 1 })
        queue.dispatch("hello", { n = 2 })
        queue.dispatch("boom", {})
        assert(queue.stats().pending == 3, "pending " .. tostring(queue.stats().pending))
        queue.drain()
        table.sort(ran)
        assert(#ran == 2 and ran[1] == 1 and ran[2] == 2, "ran " .. #ran)
        local s = queue.stats()
        assert(s.pending == 0 and s.failed == 1, "stats " .. require("ob:json").encode(s))
        -- optional functions the driver did not define are refused by name
        local ok, err = pcall(queue.status, 1)
        assert(not ok and tostring(err):find("memory") and tostring(err):find("queue.status"), tostring(err))
    "#,
    )
    .await;
}

#[tokio::test]
async fn a_driver_missing_a_required_function_is_refused_when_registered() {
    let dir = project("lua-driver-bad");
    std::fs::write(
        dir.join("bad.lua"),
        r#"require("ob:queue").register_driver("bad", { push = function() end })"#,
    )
    .unwrap();
    let rt = OrbRuntime::new(dir.clone(), Permissions::allow_all(), None, vec![]).unwrap();
    let err = rt
        .eval_source(r#"require("bad")"#, "@queue_test")
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("must define the function `reserve`"), "{err}");
}

#[tokio::test]
async fn an_unknown_driver_names_the_way_to_register_one() {
    let dir = project("lua-driver-unknown");
    std::fs::write(dir.join("config.toml"), "[queue]\ndriver = \"nope\"\n").unwrap();
    let rt = OrbRuntime::new(dir.clone(), Permissions::allow_all(), None, vec![]).unwrap();
    let err = rt
        .eval_source(r#"require("ob:queue").stats()"#, "@queue_test")
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("driver_module"), "{err}");
}

#[tokio::test(flavor = "multi_thread")]
async fn check_driver_passes_a_lua_driver_and_names_what_a_broken_one_gets_wrong() {
    let dir = project("lua-driver-check");
    std::fs::write(dir.join("memdriver.lua"), MEMORY_DRIVER).unwrap();
    std::fs::write(
        dir.join("config.toml"),
        "[queue]\ndriver = \"memory\"\ndriver_module = \"memdriver\"\n",
    )
    .unwrap();
    let rt = OrbRuntime::new(dir.clone(), Permissions::allow_all(), None, vec![]).unwrap();
    super::admin_command(rt.lua(), &["check-driver".to_string()])
        .expect("the memory driver obeys the contract");

    // A driver whose ack does nothing delivers the job again once its lease is over; one whose
    // reserve ignores the queue hands out other queues' jobs. Here: ack forgets to delete.
    let broken = MEMORY_DRIVER.replace("\"memory\"", "\"leaky\"").replace(
        "ack = function(receipt) jobs[tonumber(receipt)] = nil end,",
        "ack = function(receipt) jobs[tonumber(receipt)].state = \"ready\" end,",
    );
    std::fs::write(dir.join("leaky.lua"), broken).unwrap();
    std::fs::write(
        dir.join("config.toml"),
        "[queue]\ndriver = \"leaky\"\ndriver_module = \"leaky\"\n",
    )
    .unwrap();
    let rt = OrbRuntime::new(dir, Permissions::allow_all(), None, vec![]).unwrap();
    let err = super::admin_command(rt.lua(), &["check-driver".to_string()]).unwrap_err();
    assert!(err.to_string().contains("check(s) failed"), "{err}");
}
