//! `ob worker` and `ob queue`, end to end on a SQLite project.

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

struct Project {
    dir: PathBuf,
}

impl Project {
    /// The same project on Redis, when `ORBITA_TEST_REDIS_URL` names a server.
    fn redis(name: &str) -> Option<Self> {
        let url = std::env::var("ORBITA_TEST_REDIS_URL").ok()?;
        let p = Self::new(&format!("{name}-redis"));
        let config = std::fs::read_to_string(p.dir.join("config.toml")).unwrap();
        std::fs::write(
            p.dir.join("config.toml"),
            format!(
                "{config}\n[queue]\ndriver = \"redis\"\nredis_url = \"{url}\"\nprefix = \"orbita_w_{}_{name}\"\n",
                std::process::id()
            ),
        )
        .unwrap();
        Some(p)
    }

    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("ob-queue-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("config.toml"),
            format!("[database]\npath = '{}'\n", dir.join("app.db").display()),
        )
        .unwrap();
        Project { dir }
    }

    fn write(&self, rel: &str, content: &str) {
        std::fs::write(self.dir.join(rel), content).unwrap();
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_ob"));
        c.args(args)
            .current_dir(&self.dir)
            .env("NO_COLOR", "1")
            // The commands that change a database ask first; a test run has no terminal and no one to ask.
            .env("CI", "1")
            .env("LOG_FORMAT", "json");
        c
    }

    fn ob(&self, args: &[&str]) -> Output {
        self.command(args).output().expect("failed to run ob")
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.ob(args);
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            out.status.success(),
            "`ob {}` failed:\n{text}",
            args.join(" ")
        );
        text
    }

    /// The numbers of `ob queue stats`: (pending, running, done, failed).
    fn stats(&self) -> (i64, i64, i64, i64) {
        let text = self.ok(&["queue", "-A", "stats"]);
        let line = text
            .lines()
            .find(|l| l.starts_with("default"))
            .expect(&text);
        let n: Vec<i64> = line
            .split_whitespace()
            .skip(1)
            .take(4)
            .map(|v| v.parse().unwrap())
            .collect();
        (n[0], n[1], n[2], n[3])
    }
}

/// The worker file: it loads the same job definitions the dispatching code loads.
const WORKER: &str = r#"require("jobs")"#;

const JOBS: &str = r#"
local queue = require("ob:queue")
local cron = require("ob:cron")

queue.define("ok", function(p) return { echoed = p.n } end)
queue.define("boom", { tries = 1 }, function() error("it broke") end)
queue.define("spin", { tries = 1, timeout = 1 }, function() while true do end end)
queue.define("hang", { tries = 1, timeout = 1 }, function() cron.sleep(30) end)
queue.define("slow", { tries = 1 }, function() cron.sleep(2); return "finished" end)
"#;

#[test]
fn the_worker_runs_every_job_once_and_records_failures() {
    basic(&Project::new("basic"));
    if let Some(p) = Project::redis("basic") {
        basic(&p);
    }
}

fn basic(p: &Project) {
    p.write("jobs.lua", JOBS);
    p.write("src_worker.lua", WORKER);
    p.write(
        "dispatch.lua",
        r#"
        require("jobs")
        local queue = require("ob:queue")
        for i = 1, 6 do queue.dispatch("ok", { n = i }) end
        queue.dispatch("boom", {})
    "#,
    );
    p.ok(&["run", "-A", "dispatch.lua"]);
    assert_eq!(p.stats(), (7, 0, 0, 0));

    let log = p.ok(&[
        "worker",
        "src_worker.lua",
        "-A",
        "--stop-when-empty",
        "--concurrency",
        "3",
    ]);
    assert!(
        log.contains("worker started") && log.contains("worker stopped"),
        "{log}"
    );
    assert_eq!(p.stats(), (0, 0, 6, 1));

    let failed = p.ok(&["queue", "-A", "failed"]);
    assert!(
        failed.contains("boom") && failed.contains("it broke"),
        "{failed}"
    );
    assert!(p.ok(&["queue", "-A", "retry", "all"]).contains("1 job"));
    assert_eq!(p.stats(), (1, 0, 6, 0));
    p.ok(&["worker", "src_worker.lua", "-A", "--stop-when-empty"]);
    assert_eq!(p.stats(), (0, 0, 6, 1));
    p.ok(&["queue", "-A", "flush"]);
    assert_eq!(p.stats(), (0, 0, 6, 0));
}

#[test]
fn a_job_carries_the_request_id_of_the_code_that_dispatched_it() {
    let p = Project::new("context");
    p.write("jobs.lua", JOBS);
    p.write("src_worker.lua", WORKER);
    p.write(
        "dispatch.lua",
        r#"
        require("jobs")
        require("ob:context").add("request_id", "req-from-the-web")
        require("ob:queue").dispatch("ok", { n = 1 })
    "#,
    );
    p.ok(&["run", "-A", "dispatch.lua"]);
    let log = p.ok(&["worker", "src_worker.lua", "-A", "--stop-when-empty"]);
    let line = log
        .lines()
        .find(|l| l.contains("job done"))
        .unwrap_or_else(|| panic!("{log}"));
    assert!(line.contains("req-from-the-web"), "{line}");
}

#[test]
fn a_job_that_runs_too_long_is_stopped_whether_it_spins_or_waits() {
    let p = Project::new("timeout");
    p.write("jobs.lua", JOBS);
    p.write("src_worker.lua", WORKER);
    p.write(
        "dispatch.lua",
        r#"
        require("jobs")
        local queue = require("ob:queue")
        queue.dispatch("spin", {})
        queue.dispatch("hang", {})
    "#,
    );
    p.ok(&["run", "-A", "dispatch.lua"]);
    let started = Instant::now();
    p.ok(&[
        "worker",
        "src_worker.lua",
        "-A",
        "--stop-when-empty",
        "--concurrency",
        "2",
    ]);
    assert!(
        started.elapsed() < Duration::from_secs(15),
        "the worker was held up"
    );
    assert_eq!(p.stats(), (0, 0, 0, 2));
    let failed = p.ok(&["queue", "-A", "failed"]);
    for name in ["spin", "hang"] {
        let line = failed.lines().find(|l| l.contains(name)).expect(&failed);
        assert!(
            line.contains("exceeded its timeout") || line.contains("timed out after 1s"),
            "{line}"
        );
    }
}

#[cfg(unix)]
#[test]
fn sigterm_lets_the_running_job_finish_before_the_worker_exits() {
    drain(&Project::new("drain"));
    if let Some(p) = Project::redis("drain") {
        drain(&p);
    }
}

#[cfg(unix)]
fn drain(p: &Project) {
    p.write("jobs.lua", JOBS);
    p.write("src_worker.lua", WORKER);
    p.write(
        "dispatch.lua",
        r#"require("jobs"); require("ob:queue").dispatch("slow", {})"#,
    );
    p.ok(&["run", "-A", "dispatch.lua"]);
    let mut worker = p
        .command(&["worker", "src_worker.lua", "-A"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let running = (0..100).any(|_| {
        std::thread::sleep(Duration::from_millis(100));
        p.stats().1 == 1
    });
    assert!(running, "the job never started");
    let pid = worker.id().to_string();
    assert!(
        Command::new("kill")
            .args(["-TERM", &pid])
            .status()
            .unwrap()
            .success()
    );
    let status = worker.wait().unwrap();
    assert!(status.success(), "the worker exits cleanly: {status:?}");
    assert_eq!(p.stats(), (0, 0, 1, 0), "the job was allowed to finish");
}

#[test]
fn pause_stops_a_queue_and_resume_starts_it_again() {
    let p = Project::new("pause");
    p.write("jobs.lua", JOBS);
    p.write("src_worker.lua", WORKER);
    p.write(
        "dispatch.lua",
        r#"require("jobs"); require("ob:queue").dispatch("ok", { n = 1 })"#,
    );
    p.ok(&["run", "-A", "dispatch.lua"]);
    p.ok(&["queue", "-A", "pause", "default"]);
    p.ok(&["worker", "src_worker.lua", "-A", "--stop-when-empty"]);
    assert_eq!(p.stats(), (1, 0, 0, 0), "a paused queue is not served");
    p.ok(&["queue", "-A", "resume", "default"]);
    p.ok(&["worker", "src_worker.lua", "-A", "--stop-when-empty"]);
    assert_eq!(p.stats(), (0, 0, 1, 0));
}
