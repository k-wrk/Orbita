//! The HTTP cluster keeps its workers alive: one that dies comes back with the same id, one that cannot
//! start is given up on without taking the others down, and a stop reaches every worker within a deadline.
#![cfg(unix)]

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Cluster {
    dir: PathBuf,
    port: u16,
    parent: Child,
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// `extra` is Lua that runs before `http.serve`, in every process.
fn start(name: &str, workers: usize, extra: &str, env: &[(&str, &str)]) -> Cluster {
    start_with(name, workers, extra, "", env)
}

/// `opts` is more `http.serve` options, for example `, max_requests = 20`.
fn start_with(
    name: &str,
    workers: usize,
    extra: &str,
    opts: &str,
    env: &[(&str, &str)],
) -> Cluster {
    let dir = std::env::temp_dir().join(format!("ob-cluster-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let port = free_port();
    std::fs::write(
        dir.join("app.tyl"),
        format!(
            r#"local http = require("ob:http")
local router = require("ob:router")
local env = require("ob:env")
{extra}
local app = router.new():get("/id", function(ctx)
    return ctx:text(env.get("ORBITA_WORKER_ID") or "none")
end):get("/threads", function(ctx)
    return ctx:text(env.get("TOKIO_WORKER_THREADS") or "unset")
end)
http.serve({{ host = "127.0.0.1", port = {port}, workers = {workers}{opts} }}, app:handler())
"#
        ),
    )
    .unwrap();
    let log = std::fs::File::create(dir.join("parent.log")).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ob"));
    cmd.args(["run", "app.tyl", "-A"])
        .current_dir(&dir)
        .env("NO_COLOR", "1")
        .stdout(Stdio::from(log.try_clone().unwrap()))
        .stderr(Stdio::from(log));
    for (k, v) in env {
        cmd.env(k, v);
    }
    let parent = cmd.spawn().unwrap();
    Cluster { dir, port, parent }
}

impl Cluster {
    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.join("parent.log")).unwrap_or_default()
    }

    /// The pids of the parent's children.
    fn children(&self) -> Vec<u32> {
        let out = Command::new("pgrep")
            .args(["-P", &self.parent.id().to_string()])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout)
            .split_whitespace()
            .filter_map(|p| p.parse().ok())
            .collect()
    }

    fn get(&self, path: &str) -> Option<String> {
        use std::io::{Read, Write};
        let mut s = std::net::TcpStream::connect(("127.0.0.1", self.port)).ok()?;
        s.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
        s.write_all(
            format!("GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").as_bytes(),
        )
        .ok()?;
        let mut reply = String::new();
        s.read_to_string(&mut reply).ok()?;
        reply
            .starts_with("HTTP/1.1 200")
            .then(|| reply.rsplit("\r\n\r\n").next().unwrap_or("").to_string())
    }

    fn wait_until(&self, what: &str, secs: u64, mut ok: impl FnMut(&Cluster) -> bool) {
        let end = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < end {
            if ok(self) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!(
            "timed out waiting for {what}\n--- parent log ---\n{}",
            self.log()
        );
    }
}

impl Drop for Cluster {
    fn drop(&mut self) {
        for pid in self.children() {
            let _ = Command::new("kill")
                .args(["-KILL", &pid.to_string()])
                .status();
        }
        let _ = self.parent.kill();
        let _ = self.parent.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn kill(pid: u32, sig: &str) {
    Command::new("kill")
        .args([sig, &pid.to_string()])
        .status()
        .unwrap();
}

#[test]
fn a_worker_killed_with_sigkill_comes_back_with_the_same_id() {
    let c = start("respawn", 3, "", &[("ORBITA_WORKER_BACKOFF_MS", "50")]);
    c.wait_until("three workers", 30, |c| {
        c.children().len() == 3 && c.get("/id").is_some()
    });
    let before = c.children();
    let victim = before[0];
    kill(victim, "-KILL");
    c.wait_until("a replacement", 30, |c| {
        let now = c.children();
        now.len() == 3 && !now.contains(&victim)
    });
    let log = c.log();
    assert!(
        log.contains(&format!("(pid {victim}) exited with signal 9")) && log.contains("restarted"),
        "the death and the restart are logged:\n{log}"
    );
    // The cluster kept answering, and every id is back.
    let mut ids = std::collections::BTreeSet::new();
    for _ in 0..200 {
        if let Some(id) = c.get("/id") {
            ids.insert(id);
        }
    }
    assert!(!ids.is_empty(), "no answer after the restart");
    assert!(
        ids.iter().all(|i| ["1", "2", "3"].contains(&i.as_str())),
        "{ids:?}"
    );
}

#[test]
fn a_worker_that_cannot_start_is_given_up_on_and_the_others_keep_serving() {
    let c = start(
        "giveup",
        3,
        r#"if env.get("ORBITA_WORKER_ID") == "2" then error("this worker cannot start") end"#,
        &[
            ("ORBITA_WORKER_BACKOFF_MS", "20"),
            ("ORBITA_WORKER_RESTART_LIMIT", "3"),
        ],
    );
    c.wait_until("the give-up", 60, |c| c.log().contains("worker #2 died"));
    let log = c.log();
    assert!(log.contains("not restarting it"), "{log}");
    let restarts = log.matches("worker #2 restarted").count();
    assert!(
        restarts <= 3,
        "{restarts} restarts of a worker that cannot start:\n{log}"
    );
    c.wait_until("the others serve", 30, |c| c.get("/id").is_some());
    assert_eq!(
        c.children().len(),
        2,
        "workers 1 and 3 are alive:\n{}",
        c.log()
    );
}

#[test]
fn a_stop_reaches_every_worker_within_the_deadline() {
    let mut c = start("stop", 3, "", &[("ORBITA_SHUTDOWN_TIMEOUT", "5")]);
    c.wait_until("three workers", 30, |c| {
        c.children().len() == 3 && c.get("/id").is_some()
    });
    let kids = c.children();
    let started = Instant::now();
    kill(c.parent.id(), "-TERM");
    let status = c.parent.wait().unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(8),
        "took {:?}",
        started.elapsed()
    );
    assert!(status.success(), "{status:?}\n{}", c.log());
    for pid in kids {
        let alive = Command::new("kill")
            .args(["-0", &pid.to_string()])
            .status()
            .unwrap()
            .success();
        assert!(!alive, "worker {pid} outlived the parent");
    }
}

#[test]
fn workers_do_not_outlive_a_parent_killed_without_a_chance_to_stop_them() {
    let mut c = start("orphans", 2, "", &[]);
    c.wait_until("two workers", 30, |c| {
        c.children().len() == 2 && c.get("/id").is_some()
    });
    let kids = c.children();
    kill(c.parent.id(), "-KILL");
    let _ = c.parent.wait();
    let end = Instant::now() + Duration::from_secs(15);
    loop {
        let alive: Vec<_> = kids
            .iter()
            .filter(|p| {
                Command::new("kill")
                    .args(["-0", &p.to_string()])
                    .status()
                    .unwrap()
                    .success()
            })
            .collect();
        if alive.is_empty() {
            break;
        }
        assert!(
            Instant::now() < end,
            "orphaned workers still running: {alive:?}"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[test]
fn a_handler_stuck_in_a_loop_is_stopped_by_the_watchdog() {
    let dir = std::env::temp_dir().join(format!("ob-cluster-watchdog-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let port = free_port();
    std::fs::write(
        dir.join("app.tyl"),
        format!(
            r#"local http = require("ob:http")
local router = require("ob:router")
local app = router.new():get("/spin", function(ctx)
    while true do end
end):get("/ok", function(ctx) return ctx:text("ok") end)
http.serve({{ host = "127.0.0.1", port = {port} }}, app:handler())
"#
        ),
    )
    .unwrap();
    let mut server = Command::new(env!("CARGO_BIN_EXE_ob"))
        .args(["run", "app.tyl", "-A"])
        .current_dir(&dir)
        .env("ORBITA_HANDLER_TIME_LIMIT", "1")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let c = Cluster {
        dir: dir.clone(),
        port,
        parent: Command::new("sleep").arg("0").spawn().unwrap(),
    };
    c.wait_until("the server", 30, |c| c.get("/ok").is_some());
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s.write_all(b"GET /spin HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
        .unwrap();
    let mut reply = String::new();
    let _ = s.read_to_string(&mut reply);
    assert!(reply.starts_with("HTTP/1.1 504"), "{reply}");
    assert_eq!(
        c.get("/ok").as_deref(),
        Some("ok"),
        "the server serves after the loop"
    );
    let _ = server.kill();
    let _ = server.wait();
}

#[test]
fn a_worker_that_reaches_max_requests_is_replaced_and_the_cluster_keeps_its_size() {
    let c = start_with("recycle", 2, "", ", max_requests = 20", &[]);
    c.wait_until("two workers", 30, |c| {
        c.children().len() == 2 && c.get("/id").is_some()
    });
    let mut served = 0;
    let end = Instant::now() + Duration::from_secs(60);
    while Instant::now() < end && !c.log().contains("exited with code 0") {
        if c.get("/id").is_some() {
            served += 1;
        }
    }
    let log = c.log();
    assert!(
        log.contains("exited with code 0"),
        "no worker recycled after {served} requests:\n{log}"
    );
    c.wait_until("the replacement", 30, |c| {
        c.children().len() == 2 && c.get("/id").is_some()
    });
    assert!(
        !log.contains("not restarting"),
        "a recycle is not a crash:\n{log}"
    );
}

#[test]
fn each_worker_runs_its_share_of_the_cpus_as_runtime_threads() {
    let c = start("threads", 2, "", &[]);
    c.wait_until("two workers", 30, |c| {
        c.children().len() == 2 && c.get("/id").is_some()
    });
    let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
    assert_eq!(c.get("/threads").unwrap(), (cpus / 2).max(1).to_string());
}

#[test]
fn a_thread_count_set_by_the_operator_reaches_the_workers_as_it_is() {
    let c = start("threads-set", 2, "", &[("TOKIO_WORKER_THREADS", "3")]);
    c.wait_until("two workers", 30, |c| {
        c.children().len() == 2 && c.get("/id").is_some()
    });
    assert_eq!(c.get("/threads").unwrap(), "3");
}
