use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use anyhow::Result;

use crate::permissions::Permissions;
use crate::runtime::OrbRuntime;

/// 0 quando fora de `--watch`; incrementa (1, 2, 3...) a cada reinício no modo `--watch`.
static WATCH_BOOT_ID: AtomicU64 = AtomicU64::new(0);

pub fn watch_boot_id() -> u64 {
    WATCH_BOOT_ID.load(Ordering::Relaxed)
}

/// Executa um arquivo em modo `--watch`, recarregando automaticamente ao salvar alterações.
/// Suporta tanto scripts pontuais quanto servidores HTTP de longa duração (`http.serve`).
pub async fn run_watch(
    project_dir: &Path,
    entry_file: &Path,
    permissions: Permissions,
    script_args: Vec<String>,
) -> Result<()> {
    println!(
        "[watch] Watching for changes in '{}' (Ctrl+C to stop)...",
        project_dir.display()
    );

    let mut snapshot = take_snapshot(project_dir);

    loop {
        if let Ok(n) = crate::js_compiler::compile_project_islands(project_dir)
            && n > 0
        {
            println!("[watch] Compiled {n} island module(s) to public/islands/");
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
                _ = tokio::time::sleep(Duration::from_millis(250)) => {
                    let next = take_snapshot(project_dir);
                    if next != snapshot {
                        snapshot = next;
                        println!("\n[watch] Change detected, restarting...");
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
    match OrbRuntime::new(
        project_dir.to_path_buf(),
        permissions,
        None,
        script_args,
    ) {
        Ok(rt) => {
            if let Err(err) = rt.run_file(entry_file).await {
                eprintln!("[watch] error: {err:#}");
            }
        }
        Err(err) => {
            eprintln!("[watch] failed to initialize runtime: {err:#}");
        }
    }
}

fn take_snapshot(root: &Path) -> HashMap<PathBuf, SystemTime> {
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
