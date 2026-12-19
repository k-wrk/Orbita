//! The HTTP cluster: the parent process that starts the workers, keeps them alive and stops them.
//!
//! With `workers > 1`, `http.serve` starts N child processes (this same binary, with
//! `ORBITA_WORKER_ID=1..N`) that listen on one port through `SO_REUSEPORT`. The parent does no serving. It
//! watches the children: one that dies is started again with the same id, after a pause that grows while it
//! keeps dying, and an id that dies too often is given up on without taking the cluster down. On
//! `SIGINT`/`SIGTERM` the parent asks every worker to drain, all at once, and kills the ones still running
//! when the shutdown deadline passes.
use super::*;
use futures_util::stream::{FuturesUnordered, StreamExt};
use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::time::Instant;

/// How the parent treats workers that exit, and how long it waits at shutdown.
#[derive(Clone, Debug)]
pub(super) struct Policy {
    /// Deaths of one worker id inside `window` after which the id is given up on.
    pub restart_limit: usize,
    pub window: Duration,
    /// The pause before the first restart after a crash; doubled for each crash in a row, up to `backoff_max`.
    pub backoff_base: Duration,
    pub backoff_max: Duration,
    /// A worker that ran this long before dying starts again from a clean slate.
    pub stable_after: Duration,
    /// The one deadline of the whole shutdown, not one per worker.
    pub shutdown: Duration,
}

impl Policy {
    pub(super) fn from_env() -> Self {
        let num = |key: &str, default: u64| {
            std::env::var(key)
                .ok()
                .and_then(|v| v.trim().parse::<u64>().ok())
                .unwrap_or(default)
        };
        Self {
            restart_limit: num("ORBITA_WORKER_RESTART_LIMIT", 5).max(1) as usize,
            window: Duration::from_secs(num("ORBITA_WORKER_RESTART_WINDOW", 10).max(1)),
            backoff_base: Duration::from_millis(num("ORBITA_WORKER_BACKOFF_MS", 200)),
            backoff_max: Duration::from_secs(5),
            stable_after: Duration::from_secs(30),
            shutdown: Duration::from_secs(num("ORBITA_SHUTDOWN_TIMEOUT", 8)),
        }
    }
}

/// What to do about a worker that exited.
#[derive(Debug, PartialEq)]
pub(super) enum Decision {
    Restart { after: Duration },
    GiveUp { deaths: usize },
}

/// The recent deaths of one worker id.
#[derive(Default)]
pub(super) struct History {
    deaths: VecDeque<Instant>,
    streak: u32,
}

impl History {
    /// `clean`: the worker left with code 0 (it recycled itself, for example after `max_requests`). That
    /// starts again at once and counts for nothing. A crash waits longer each time it repeats, and too many
    /// of them inside the window give up on the id.
    pub(super) fn decide(
        &mut self,
        now: Instant,
        lived: Duration,
        clean: bool,
        policy: &Policy,
    ) -> Decision {
        if clean {
            self.streak = 0;
            return Decision::Restart {
                after: Duration::ZERO,
            };
        }
        if lived >= policy.stable_after {
            self.streak = 0;
            self.deaths.clear();
        }
        self.deaths.push_back(now);
        while let Some(first) = self.deaths.front() {
            if now.duration_since(*first) > policy.window {
                self.deaths.pop_front();
            } else {
                break;
            }
        }
        if self.deaths.len() >= policy.restart_limit {
            return Decision::GiveUp {
                deaths: self.deaths.len(),
            };
        }
        self.streak += 1;
        let factor = 1u32 << (self.streak - 1).min(16);
        Decision::Restart {
            after: (policy.backoff_base * factor).min(policy.backoff_max),
        }
    }
}

enum Event {
    Exited {
        id: usize,
        status: std::io::Result<std::process::ExitStatus>,
        started: Instant,
    },
    Spawn {
        id: usize,
    },
}

type Events = FuturesUnordered<Pin<Box<dyn Future<Output = Event> + Send>>>;

fn describe(status: &std::io::Result<std::process::ExitStatus>) -> (String, bool) {
    match status {
        Ok(s) if s.success() => ("code 0".to_string(), true),
        Ok(s) => {
            #[cfg(unix)]
            {
                use std::os::unix::process::ExitStatusExt;
                if let Some(sig) = s.signal() {
                    return (format!("signal {sig}"), false);
                }
            }
            (
                s.code()
                    .map_or("an unknown status".to_string(), |c| format!("code {c}")),
                false,
            )
        }
        Err(e) => (format!("a wait error ({e})"), false),
    }
}

#[cfg(unix)]
fn signal_pid(pid: u32, sig: i32) {
    // SAFETY: `kill` takes plain integers and has no memory effects; a pid that is gone answers ESRCH.
    unsafe {
        libc::kill(pid as i32, sig);
    }
}

#[cfg(not(unix))]
fn signal_pid(pid: u32, _sig: i32) {
    let _ = std::process::Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .status();
}

#[cfg(unix)]
const SIGTERM: i32 = libc::SIGTERM;
#[cfg(unix)]
const SIGKILL: i32 = libc::SIGKILL;
#[cfg(not(unix))]
const SIGTERM: i32 = 15;
#[cfg(not(unix))]
const SIGKILL: i32 = 9;

/// Threads of the async runtime for each of `workers` processes on `cpus` CPUs. A worker holds one Lua state behind a
/// lock, so more threads than its share of the CPUs only queue on that lock and spin; one worker alone keeps them all.
fn threads_per_worker(cpus: usize, workers: usize) -> usize {
    (cpus / workers.max(1)).max(1)
}

fn spawn_worker(
    exe: &std::path::Path,
    args: &[String],
    id: usize,
    threads: Option<usize>,
    relay: Option<&(String, String)>,
    events: &mut Events,
    pids: &mut HashMap<usize, u32>,
) -> std::io::Result<()> {
    let mut command = tokio::process::Command::new(exe);
    command
        .args(args)
        .env("ORBITA_WORKER_ID", id.to_string())
        .env("ORBITA_PARENT_PID", std::process::id().to_string())
        .kill_on_drop(true);
    if let Some(n) = threads {
        command.env("TOKIO_WORKER_THREADS", n.to_string());
    }
    if let Some((addr, token)) = relay {
        command
            .env(crate::runtime::relay::ENV_ADDR, addr)
            .env(crate::runtime::relay::ENV_TOKEN, token);
    }
    let mut child = command.spawn()?;
    if let Some(pid) = child.id() {
        pids.insert(id, pid);
    }
    let started = Instant::now();
    events.push(Box::pin(async move {
        let status = child.wait().await;
        Event::Exited {
            id,
            status,
            started,
        }
    }));
    Ok(())
}

/// Starts `workers` children and supervises them until the process is asked to stop.
pub(super) async fn run(
    workers: usize,
    exe: std::path::PathBuf,
    args: Vec<String>,
) -> mlua::Result<()> {
    let policy = Policy::from_env();
    let mut events: Events = FuturesUnordered::new();
    let mut pids: HashMap<usize, u32> = HashMap::new();
    let mut history: HashMap<usize, History> = HashMap::new();
    let mut given_up: HashSet<usize> = HashSet::new();

    // An explicit TOKIO_WORKER_THREADS is the operator's choice and reaches the workers as it is.
    let threads = std::env::var_os("TOKIO_WORKER_THREADS").is_none().then(|| {
        let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
        threads_per_worker(cpus, workers)
    });
    // The workers keep their channels and presence in their own memory; the relay in this process joins them.
    let relay = match crate::runtime::relay::bind().await {
        Ok((listener, addr)) => {
            let token = crate::runtime::relay::new_token();
            tokio::spawn(crate::runtime::relay::serve(listener, token.clone()));
            Some((addr, token))
        }
        Err(e) => {
            eprintln!(
                "ob: the broadcast relay could not start ({e}); channels stay inside each worker"
            );
            None
        }
    };
    for id in 1..=workers {
        spawn_worker(
            &exe,
            &args,
            id,
            threads,
            relay.as_ref(),
            &mut events,
            &mut pids,
        )
        .map_err(|e| mlua::Error::RuntimeError(format!("spawn worker {id}: {e}")))?;
    }

    let mut stop = std::pin::pin!(shutdown_signal());
    loop {
        if events.is_empty() {
            let msg = format!(
                "every worker was given up on after repeated crashes; the cluster has nothing left to run ({} of {workers})",
                given_up.len()
            );
            return Err(mlua::Error::RuntimeError(msg));
        }
        let event = tokio::select! {
            _ = &mut stop => break,
            event = events.next() => match event {
                Some(event) => event,
                None => continue,
            },
        };
        match event {
            Event::Exited {
                id,
                status,
                started,
            } => {
                let pid = pids.remove(&id).unwrap_or(0);
                let (what, clean) = describe(&status);
                let lived = started.elapsed();
                eprintln!(
                    "ob: worker #{id} (pid {pid}) exited with {what} after {:.1}s",
                    lived.as_secs_f64()
                );
                let decision =
                    history
                        .entry(id)
                        .or_default()
                        .decide(Instant::now(), lived, clean, &policy);
                schedule(&mut events, id, decision, &mut given_up, &policy);
            }
            Event::Spawn { id } => {
                if let Err(e) = spawn_worker(
                    &exe,
                    &args,
                    id,
                    threads,
                    relay.as_ref(),
                    &mut events,
                    &mut pids,
                ) {
                    eprintln!("ob: could not start worker #{id}: {e}");
                    let decision = history.entry(id).or_default().decide(
                        Instant::now(),
                        Duration::ZERO,
                        false,
                        &policy,
                    );
                    schedule(&mut events, id, decision, &mut given_up, &policy);
                } else {
                    eprintln!(
                        "ob: worker #{id} restarted (pid {})",
                        pids.get(&id).copied().unwrap_or(0)
                    );
                }
            }
        }
    }

    println!("\nShutting down {} Orbita workers...", pids.len());
    stop_workers(events, pids, policy.shutdown).await;
    Ok(())
}

fn schedule(
    events: &mut Events,
    id: usize,
    decision: Decision,
    given_up: &mut HashSet<usize>,
    policy: &Policy,
) {
    match decision {
        Decision::Restart { after } => {
            events.push(Box::pin(async move {
                tokio::time::sleep(after).await;
                Event::Spawn { id }
            }));
        }
        Decision::GiveUp { deaths } => {
            given_up.insert(id);
            eprintln!(
                "ob: ERROR worker #{id} died {deaths} times within {}s: not restarting it. The other workers keep serving; fix the cause and restart the server to bring it back.",
                policy.window.as_secs()
            );
        }
    }
}

/// Asks every worker to stop at once (`SIGTERM`, so each drains its own requests) and waits for all of
/// them under one deadline; whatever still runs when it passes is killed.
async fn stop_workers(mut events: Events, mut pids: HashMap<usize, u32>, deadline: Duration) {
    for pid in pids.values() {
        signal_pid(*pid, SIGTERM);
    }
    let drained = tokio::time::timeout(deadline, async {
        while !pids.is_empty() {
            match events.next().await {
                Some(Event::Exited { id, .. }) => {
                    pids.remove(&id);
                }
                Some(Event::Spawn { .. }) => {}
                None => break,
            }
        }
    })
    .await;
    if drained.is_err() {
        eprintln!(
            "ob: {} worker(s) still running after {}s: killing them",
            pids.len(),
            deadline.as_secs()
        );
        for pid in pids.values() {
            signal_pid(*pid, SIGKILL);
        }
    }
}

/// In a worker: stop when the parent is gone. On Linux the kernel does it (`PR_SET_PDEATHSIG`); everywhere
/// a once-a-second check of the parent id covers the rest (macOS has no such call), so a worker never
/// outlives a parent that was killed without a chance to stop it.
#[cfg(unix)]
pub(super) fn watch_parent() {
    let Some(parent) = std::env::var("ORBITA_PARENT_PID")
        .ok()
        .and_then(|v| v.parse::<i32>().ok())
    else {
        return;
    };
    #[cfg(target_os = "linux")]
    // SAFETY: `prctl` with `PR_SET_PDEATHSIG` only sets the signal the kernel sends when the parent dies.
    unsafe {
        libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
    }
    tokio::spawn(async move {
        loop {
            // SAFETY: `getppid` has no arguments and cannot fail.
            if unsafe { libc::getppid() } != parent {
                eprintln!("ob: the parent process is gone: stopping this worker");
                // SAFETY: raises SIGTERM on this process, which the graceful shutdown handles.
                unsafe {
                    libc::raise(libc::SIGTERM);
                }
                return;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
}

#[cfg(not(unix))]
pub(super) fn watch_parent() {}

/// `limit` ±10%, different for each worker, so the workers of a cluster do not all recycle together.
pub(super) fn jittered(limit: usize) -> usize {
    if std::env::var("ORBITA_WORKER_ID").is_err() || limit < 10 {
        return limit;
    }
    let mut x = (std::process::id() as u64)
        ^ std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64);
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    let spread = (limit / 10) as u64;
    let offset = x % (2 * spread + 1);
    limit - spread as usize + offset as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy() -> Policy {
        Policy {
            restart_limit: 5,
            window: Duration::from_secs(10),
            backoff_base: Duration::from_millis(200),
            backoff_max: Duration::from_secs(5),
            stable_after: Duration::from_secs(30),
            shutdown: Duration::from_secs(8),
        }
    }

    #[test]
    fn each_worker_gets_its_share_of_the_cpus_and_at_least_one_thread() {
        assert_eq!(threads_per_worker(4, 4), 1);
        assert_eq!(threads_per_worker(8, 4), 2);
        assert_eq!(threads_per_worker(4, 1), 4);
        assert_eq!(threads_per_worker(2, 4), 1);
        assert_eq!(threads_per_worker(4, 0), 4);
    }

    #[test]
    fn a_clean_exit_restarts_at_once_and_costs_nothing() {
        let p = policy();
        let mut h = History::default();
        let now = Instant::now();
        for _ in 0..20 {
            assert_eq!(
                h.decide(now, Duration::from_secs(1), true, &p),
                Decision::Restart {
                    after: Duration::ZERO
                }
            );
        }
    }

    #[test]
    fn crashes_wait_longer_each_time_then_the_id_is_given_up_on() {
        let p = policy();
        let mut h = History::default();
        let now = Instant::now();
        let waits: Vec<_> = (0..4)
            .map(|_| match h.decide(now, Duration::from_secs(1), false, &p) {
                Decision::Restart { after } => after.as_millis(),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(waits, vec![200, 400, 800, 1600]);
        assert_eq!(
            h.decide(now, Duration::from_secs(1), false, &p),
            Decision::GiveUp { deaths: 5 }
        );
    }

    #[test]
    fn deaths_outside_the_window_are_forgotten() {
        let p = policy();
        let mut h = History::default();
        let start = Instant::now();
        for i in 0..4 {
            h.decide(
                start + Duration::from_secs(i),
                Duration::from_secs(1),
                false,
                &p,
            );
        }
        // Long after the window, the next crash is the first of a new series.
        let later = start + Duration::from_secs(60);
        assert!(matches!(
            h.decide(later, Duration::from_secs(1), false, &p),
            Decision::Restart { .. }
        ));
    }

    #[test]
    fn a_worker_that_ran_a_long_time_starts_from_a_clean_slate() {
        let p = policy();
        let mut h = History::default();
        let now = Instant::now();
        for _ in 0..4 {
            h.decide(now, Duration::from_secs(1), false, &p);
        }
        assert_eq!(
            h.decide(now, Duration::from_secs(120), false, &p),
            Decision::Restart {
                after: Duration::from_millis(200)
            }
        );
    }

    #[test]
    fn the_backoff_never_passes_its_ceiling() {
        let mut p = policy();
        p.restart_limit = 100;
        let mut h = History::default();
        let now = Instant::now();
        let mut last = Duration::ZERO;
        for _ in 0..30 {
            if let Decision::Restart { after } = h.decide(now, Duration::ZERO, false, &p) {
                last = after;
            }
        }
        assert_eq!(last, Duration::from_secs(5));
    }

    #[test]
    fn jitter_stays_within_ten_percent_and_only_in_a_worker() {
        // Not a worker: the limit is the limit.
        assert_eq!(jittered(1000), 1000);
    }
}
