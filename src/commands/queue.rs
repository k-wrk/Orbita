use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

use crate::cli::PermissionFlags;
use crate::runtime::OrbRuntime;

/// Files tried, in order, when `ob worker` gets no file.
const DEFAULT_WORKER_ENTRIES: &[&str] = &[
    "src/worker.tyl",
    "src/worker.lua",
    "worker.tyl",
    "worker.lua",
];

pub struct WorkerArgs {
    pub queues: String,
    pub concurrency: usize,
    pub max_jobs: Option<usize>,
    pub max_time: Option<u64>,
    pub sleep: u64,
    pub stop_when_empty: bool,
    pub grace: u64,
}

fn worker_entry(cwd: &Path, file: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(f) = file {
        let path = if f.is_absolute() { f } else { cwd.join(f) };
        if !path.is_file() {
            bail!(
                "worker file '{}' does not exist{}",
                path.display(),
                crate::style::missing_file_hint(&path)
            );
        }
        return Ok(path);
    }
    DEFAULT_WORKER_ENTRIES
        .iter()
        .map(|rel| cwd.join(rel))
        .find(|p| p.is_file())
        .ok_or_else(|| {
            anyhow::anyhow!(
                "no worker file found. Create src/worker.tyl that requires your jobs \
                 (each calls queue.define), or run `ob worker <file>`"
            )
        })
}

/// `ob worker`: runs the file that defines the jobs, then the worker loop.
pub async fn worker(
    cwd: &Path,
    file: Option<PathBuf>,
    args: WorkerArgs,
    perms: PermissionFlags,
) -> Result<()> {
    let entry = worker_entry(cwd, file)?;
    let rt = OrbRuntime::new(
        cwd.to_path_buf(),
        perms.resolve_with_manifest(cwd),
        None,
        vec![],
    )?;
    rt.run_file(&entry).await?;

    let lua = rt.lua();
    let opts = lua.create_table()?;
    opts.set("queue", args.queues)?;
    opts.set("concurrency", args.concurrency)?;
    opts.set("max_jobs", args.max_jobs)?;
    opts.set("max_time", args.max_time)?;
    opts.set("sleep", args.sleep)?;
    opts.set("stop_when_empty", args.stop_when_empty)?;
    opts.set("grace", args.grace)?;
    let require: mlua::Function = lua.globals().get("require")?;
    let queue: mlua::Table = require.call("ob:queue")?;
    let work: mlua::Function = queue.get("work")?;
    work.call_async::<usize>(opts)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(())
}

/// `ob queue ...`
pub fn command(cwd: &Path, args: Vec<String>, perms: PermissionFlags) -> Result<()> {
    let rt = OrbRuntime::new(
        cwd.to_path_buf(),
        perms.resolve_with_manifest(cwd),
        None,
        vec![],
    )?;
    crate::runtime::queue::admin_command(rt.lua(), &args)
}
