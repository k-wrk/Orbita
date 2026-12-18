use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use anyhow::Result;

use crate::permissions::Permissions;
use crate::runtime::OrbRuntime;
use crate::style::{Level, Style, log_line};

/// 0 outside `--watch`; increments (1, 2, 3...) on every restart in `--watch` mode.
static WATCH_BOOT_ID: AtomicU64 = AtomicU64::new(0);

pub fn watch_boot_id() -> u64 {
    WATCH_BOOT_ID.load(Ordering::Relaxed)
}

/// Waits for Ctrl+C. On Unix the handler is installed when this is created, so no signal is lost
/// between two polls; creating it also stops the default action (the process no longer dies on the
/// first Ctrl+C by itself), which is why `run_watch` has to end the process on its own.
pub(crate) struct Interrupt {
    #[cfg(unix)]
    sig: Option<tokio::signal::unix::Signal>,
}

impl Interrupt {
    pub(crate) fn new() -> Self {
        Interrupt {
            #[cfg(unix)]
            sig: tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt()).ok(),
        }
    }

    pub(crate) async fn next(&mut self) {
        #[cfg(unix)]
        match self.sig.as_mut() {
            Some(sig) => {
                sig.recv().await;
            }
            None => std::future::pending::<()>().await,
        }
        #[cfg(not(unix))]
        let _ = tokio::signal::ctrl_c().await;
    }
}

/// How long a server gets to finish its open requests after Ctrl+C (the server itself waits up to
/// five seconds).
const STOP_GRACE: Duration = Duration::from_secs(7);

/// Runs a file in `--watch` mode, reloading automatically when changes are saved.
/// Supports both one-off scripts and long-running HTTP servers (`http.serve`).
pub async fn run_watch(
    project_dir: &Path,
    entry_file: &Path,
    permissions: Permissions,
    script_args: Vec<String>,
) -> Result<()> {
    println!(
        "{}",
        log_line(
            &Style::stdout(),
            Level::Info,
            format!(
                "watch: watching for changes in '{}' (Ctrl+C to stop)",
                project_dir.display()
            )
        )
    );

    let mut snapshot = take_snapshot(project_dir);
    let mut interrupt = Interrupt::new();

    loop {
        if let Ok(n) = crate::js_compiler::compile_project_islands(project_dir)
            && n > 0
        {
            println!(
                "{}",
                log_line(
                    &Style::stdout(),
                    Level::Info,
                    format!("watch: compiled {n} island module(s) to public/islands/")
                )
            );
        }
        WATCH_BOOT_ID.fetch_add(1, Ordering::Relaxed);
        let mut run_fut = std::pin::pin!(execute_once(
            project_dir,
            entry_file,
            permissions.clone(),
            script_args.clone(),
        ));
        let mut finished = false;

        loop {
            tokio::select! {
                _ = &mut run_fut, if !finished => {
                    finished = true;
                }
                _ = interrupt.next() => {
                    // Ctrl+C ends the watch. A server got the same signal and is finishing its open
                    // requests: let it, but not for long, and a second Ctrl+C ends it at once.
                    if !finished {
                        println!(
                            "{}",
                            log_line(
                                &Style::stdout(),
                                Level::Info,
                                "watch: stopping (Ctrl+C again to force)"
                            )
                        );
                        tokio::select! {
                            _ = &mut run_fut => {}
                            _ = tokio::time::sleep(STOP_GRACE) => {}
                            _ = interrupt.next() => {}
                        }
                    }
                    return Ok(());
                }
                _ = tokio::time::sleep(Duration::from_millis(250)) => {
                    let next = take_snapshot(project_dir);
                    if next != snapshot {
                        snapshot = next;
                        println!(
                            "{}",
                            log_line(
                                &Style::stdout(),
                                Level::Info,
                                "watch: change detected, restarting"
                            )
                        );
                        crate::runtime::auth::forget_secrets();
                        break;
                    }
                }
            }
        }
        // Dropping `run_fut` here immediately drops OrbRuntime and any active TcpListener,
        // freeing the port before the next iteration binds it again.
    }
}

async fn execute_once(
    project_dir: &Path,
    entry_file: &Path,
    permissions: Permissions,
    script_args: Vec<String>,
) {
    match OrbRuntime::new(project_dir.to_path_buf(), permissions, None, script_args) {
        Ok(rt) => {
            if let Err(err) = rt.run_file(entry_file).await {
                eprintln!(
                    "{}",
                    log_line(&Style::stderr(), Level::Error, format!("watch: {err:#}"))
                );
            }
        }
        Err(err) => {
            eprintln!(
                "{}",
                log_line(
                    &Style::stderr(),
                    Level::Error,
                    format!("watch: failed to initialize runtime: {err:#}")
                )
            );
        }
    }
}

pub(crate) fn take_snapshot(root: &Path) -> HashMap<PathBuf, SystemTime> {
    let mut map = HashMap::new();
    scan_dir(root, &mut map);
    map
}

fn scan_dir(dir: &Path, out: &mut HashMap<PathBuf, SystemTime>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if path.is_dir() {
            if matches!(
                name.as_str(),
                ".git" | ".ob" | "target" | "node_modules" | "dist"
            ) {
                continue;
            }
            scan_dir(&path, out);
        } else if is_watched_file(&name)
            && let Ok(meta) = entry.metadata()
            && let Ok(mtime) = meta.modified()
        {
            out.insert(path, mtime);
        }
    }
}

fn is_watched_file(name: &str) -> bool {
    name.ends_with(".lua")
        || name.ends_with(".tyl")
        || name.ends_with(".luax")
        || name.ends_with(".tylx")
        || name.ends_with(".css")
        || name.ends_with(".js")
        || name.ends_with(".html")
        || name.ends_with(".sql")
        || name == "ob.toml"
}
