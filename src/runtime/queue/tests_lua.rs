//! Tests of the drivers written in Lua, `ob queue check-driver` and batches.

use crate::permissions::Permissions;
use crate::runtime::OrbRuntime;

use super::tests::{project, run_each_with_sqs, run_in};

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

#[tokio::test]
async fn a_batch_runs_its_callbacks_once_and_counts_its_jobs() {
    run_each_with_sqs(
        "batch",
        r#"
        local queue = require("ob:queue")
        local seen = { ok = {}, success = 0, finish = 0, failure = 0, last = nil }
        queue.define("row", { tries = 1 }, function(p) seen.ok[#seen.ok + 1] = p.n end)
        queue.define("done", {}, function(p) seen.success = seen.success + 1; seen.last = p end)
        queue.define("finish", {}, function(p) seen.finish = seen.finish + 1 end)
        queue.define("broke", {}, function(p) seen.failure = seen.failure + 1; seen.err = p.error end)
        queue.define("bad", { tries = 1 }, function() error("row is bad") end)

        local id = queue.batch({ { "row", { n = 1 } }, { "row", { n = 2 } }, { "row", { n = 3 } } },
            { name = "import", on_success = "done", on_failure = "broke", on_finish = "finish" })
        assert(queue.batch_status(id).pending == 3)
        queue.drain()   -- the three rows
        queue.drain()   -- the callbacks
        local st = queue.batch_status(id)
        assert(st.total == 3 and st.done == 3 and st.failed == 0 and st.finished and not st.cancelled,
            require("ob:json").encode(st))
        assert(#seen.ok == 3 and seen.success == 1 and seen.finish == 1 and seen.failure == 0)
        assert(seen.last.batch == id and seen.last.name == "import" and seen.last.total == 3)

        -- a failure: on_failure once with the error, the rest skipped, on_finish once, no on_success
        seen.ok, seen.success, seen.finish = {}, 0, 0
        local id2 = queue.batch({ { "bad", {} }, { "row", { n = 9 } }, { "row", { n = 10 } } },
            { on_success = "done", on_failure = "broke", on_finish = "finish" })
        for _ = 1, 4 do queue.drain() end
        local st2 = queue.batch_status(id2)
        assert(st2.failed == 1 and st2.finished and st2.cancelled, require("ob:json").encode(st2))
        assert(seen.failure == 1 and tostring(seen.err):find("row is bad"), tostring(seen.err))
        assert(#seen.ok == 0, "the rest of the batch was skipped")
        assert(seen.finish == 1 and seen.success == 0)

        -- allow_failures: the others run and on_success is still withheld
        local id3 = queue.batch({ { "bad", {} }, { "row", { n = 5 } } }, { allow_failures = true, on_finish = "finish" })
        for _ = 1, 3 do queue.drain() end
        local st3 = queue.batch_status(id3)
        assert(st3.done == 1 and st3.failed == 1 and st3.finished and not st3.cancelled, require("ob:json").encode(st3))

        -- cancel_batch skips what has not started
        local id4 = queue.batch({ { "row", { n = 7 } } }, {})
        queue.cancel_batch(id4)
        for _ = 1, 2 do queue.drain() end
        assert(queue.batch_status(id4).finished and not table.concat(seen.ok, ","):find("7"))
        assert(queue.batch_status("does-not-exist") == nil)
    "#,
    )
    .await;
}
