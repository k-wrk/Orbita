//! `ob queue check-driver`: the rules every driver must obey, run against the configured one.
//!
//! It works on a queue of its own (`ob_check_<random>`) so jobs of the application are not
//! touched, and it leaves nothing behind but, on a driver that cannot flush, the failed job of the
//! `fail` check.

use std::sync::Arc;

use mlua::Lua;

use super::driver::{Driver, PushOutcome};
use super::job::{Job, now_ms};

type Check = Result<(), String>;

fn job(queue: &str, tag: &str) -> Job {
    Job {
        id: None,
        name: "check".into(),
        queue: queue.into(),
        payload: format!("{{\"tag\":\"{tag}\"}}"),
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

fn e(err: mlua::Error) -> String {
    err.to_string()
}

fn push(d: &dyn Driver, lua: &Lua, j: &Job) -> Check {
    match d.push(lua, j).map_err(e)? {
        PushOutcome::Pushed(_) => Ok(()),
        PushOutcome::Duplicate => {
            Err("push reported a duplicate for a job without a unique_key".into())
        }
    }
}

fn reserve(d: &dyn Driver, lua: &Lua, q: &str, limit: usize) -> Result<Vec<Job>, String> {
    d.reserve(lua, &[q.to_string()], limit, Some(60)).map_err(e)
}

/// Runs every check and prints one line each. Returns an error if any failed.
pub fn run(lua: &Lua, driver: Arc<dyn Driver>) -> anyhow::Result<()> {
    let d = driver.as_ref();
    let q = format!("ob_check_{}", crate::runtime::request_id::generate());
    let caps = d.capabilities();
    let mut failures = 0;
    let mut report = |name: &str, r: Check| match r {
        Ok(()) => println!("  ok    {name}"),
        Err(msg) => {
            failures += 1;
            println!("  FAIL  {name}: {msg}");
        }
    };
    println!("driver \"{}\"", d.name());

    report(
        "a pushed job is reserved once, with attempts = 1",
        (|| {
            push(d, lua, &job(&q, "a"))?;
            let got = reserve(d, lua, &q, 5)?;
            if got.len() != 1 {
                return Err(format!("reserve returned {} jobs, expected 1", got.len()));
            }
            if got[0].attempts != 1 {
                return Err(format!("attempts is {}, expected 1", got[0].attempts));
            }
            if !reserve(d, lua, &q, 5)?.is_empty() {
                return Err("a reserved job was delivered again before its lease ended".into());
            }
            d.ack(lua, &got[0], None).map_err(e)?;
            if !reserve(d, lua, &q, 5)?.is_empty() {
                return Err("an acknowledged job came back".into());
            }
            Ok(())
        })(),
    );

    report(
        "the payload and name arrive unchanged",
        (|| {
            let mut j = job(&q, "payload");
            // "a\u{e7}\u{e3}o \u{2713}": text outside ASCII must survive the trip.
            j.payload = "{\"unicode\":\"a\u{e7}\u{e3}o \u{2713}\",\"n\":[1,2,3]}".into();
            push(d, lua, &j)?;
            let got = reserve(d, lua, &q, 1)?;
            let first = got.first().ok_or("the job was not reserved")?;
            if first.payload != j.payload || first.name != "check" {
                return Err(format!("got {:?} / {:?}", first.name, first.payload));
            }
            d.ack(lua, first, None).map_err(e)
        })(),
    );

    report(
        "a released job is delivered again with attempts + 1",
        (|| {
            push(d, lua, &job(&q, "r"))?;
            let first = reserve(d, lua, &q, 1)?.pop().ok_or("not reserved")?;
            d.release(lua, &first, 0, "boom").map_err(e)?;
            std::thread::sleep(std::time::Duration::from_millis(1100));
            let again = reserve(d, lua, &q, 1)?
                .pop()
                .ok_or("a released job (delay 0) was not delivered again")?;
            if again.attempts != 2 {
                return Err(format!("attempts is {}, expected 2", again.attempts));
            }
            d.ack(lua, &again, None).map_err(e)
        })(),
    );

    report(
        "a job that is failed is not delivered again",
        (|| {
            push(d, lua, &job(&q, "f"))?;
            let j = reserve(d, lua, &q, 1)?.pop().ok_or("not reserved")?;
            d.fail(lua, &j, "it broke").map_err(e)?;
            if !reserve(d, lua, &q, 1)?.is_empty() {
                return Err("a failed job was delivered again".into());
            }
            if caps.stats {
                let st = d.stats(lua, Some(&q)).map_err(e)?;
                if st.failed != 1 {
                    return Err(format!("stats.failed is {}, expected 1", st.failed));
                }
            }
            Ok(())
        })(),
    );

    report(
        "reserve hands out each job once, up to the limit",
        (|| {
            for i in 0..6 {
                push(d, lua, &job(&q, &format!("m{i}")))?;
            }
            let mut seen = Vec::new();
            for _ in 0..3 {
                for j in reserve(d, lua, &q, 2)? {
                    seen.push(j.payload.clone());
                    d.ack(lua, &j, None).map_err(e)?;
                }
            }
            seen.sort();
            let total = seen.len();
            seen.dedup();
            if total != 6 || seen.len() != 6 {
                return Err(format!(
                    "{total} deliveries, {} distinct, expected 6/6",
                    seen.len()
                ));
            }
            Ok(())
        })(),
    );

    if caps.delay {
        report(
            "a delayed job waits for its time",
            (|| {
                let mut j = job(&q, "later");
                j.available_at = now_ms() + 3_000;
                push(d, lua, &j)?;
                if !reserve(d, lua, &q, 1)?.is_empty() {
                    return Err("a job with a delay was reserved at once".into());
                }
                std::thread::sleep(std::time::Duration::from_millis(3_300));
                let got = reserve(d, lua, &q, 1)?
                    .pop()
                    .ok_or("the job was not ready after its delay")?;
                d.ack(lua, &got, None).map_err(e)
            })(),
        );
    }

    if caps.stats {
        report(
            "stats count pending jobs",
            (|| {
                push(d, lua, &job(&q, "s1"))?;
                push(d, lua, &job(&q, "s2"))?;
                let st = d.stats(lua, Some(&q)).map_err(e)?;
                if st.pending != 2 {
                    return Err(format!("pending is {}, expected 2", st.pending));
                }
                for j in reserve(d, lua, &q, 5)? {
                    d.ack(lua, &j, None).map_err(e)?;
                }
                Ok(())
            })(),
        );
    }

    if caps.failed {
        report(
            "failed jobs can be listed",
            (|| {
                let list = d.failed(lua, 100).map_err(e)?;
                if list.is_empty() {
                    return Err("the failed job of the earlier check is not listed".into());
                }
                Ok(())
            })(),
        );
    }

    if let Some(store) = d.store() {
        report(
            "the lock store admits one holder and counts hits",
            (|| {
                let key = format!("check:{q}");
                if !store.acquire(lua, &key, 30).map_err(e)? {
                    return Err("the first acquire was refused".into());
                }
                if store.acquire(lua, &key, 30).map_err(e)? {
                    return Err("a second acquire of a held lock succeeded".into());
                }
                store.release(lua, &key).map_err(e)?;
                if !store.acquire(lua, &key, 30).map_err(e)? {
                    return Err("acquire after release was refused".into());
                }
                store.release(lua, &key).map_err(e)?;
                let a = store.hit(lua, &format!("hit:{q}"), 30).map_err(e)?;
                let b = store.hit(lua, &format!("hit:{q}"), 30).map_err(e)?;
                if b != a + 1 {
                    return Err(format!("hit counted {a} then {b}"));
                }
                Ok(())
            })(),
        );
    }

    if caps.failed {
        let _ = d.flush(lua);
    }
    if failures > 0 {
        anyhow::bail!("{failures} check(s) failed: the driver does not obey the queue contract");
    }
    println!("all checks passed");
    Ok(())
}
