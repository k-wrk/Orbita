use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

use crate::cli::PermissionFlags;
use crate::runtime::OrbRuntime;
use crate::runtime::router;

/// Entry points tried, in order, when no file is given.
const DEFAULT_ENTRIES: &[&str] = &[
    "src/main.tyl",
    "src/main.lua",
    "src/server.tyl",
    "src/server.lua",
];

/// Finds the file to run: the one given, or the first default entry that exists.
pub fn resolve_entry(cwd: &Path, file: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(f) = file {
        let path = if f.is_absolute() { f } else { cwd.join(f) };
        if !path.is_file() {
            bail!(
                "entry file '{}' does not exist{}",
                path.display(),
                crate::style::missing_file_hint(&path)
            );
        }
        return Ok(path);
    }
    DEFAULT_ENTRIES
        .iter()
        .map(|rel| cwd.join(rel))
        .find(|p| p.is_file())
        .ok_or_else(|| {
            anyhow::anyhow!(
                "no entry point found (looked for {}); pass the file: `ob routes path/to/main.tyl`",
                DEFAULT_ENTRIES.join(", ")
            )
        })
}

/// `ob routes`: runs the entry point with the HTTP server disabled and prints the table.
///
/// The entry point *does* run, so top-level code (creating tables, loading config) executes as
/// it would under `ob run`; only `http.serve` is skipped.
pub async fn routes(
    cwd: &Path,
    file: Option<PathBuf>,
    json: bool,
    perms: PermissionFlags,
) -> Result<()> {
    let entry = resolve_entry(cwd, file)?;
    router::set_dump_mode(true);
    let rt = OrbRuntime::new(
        cwd.to_path_buf(),
        perms.resolve_with_manifest(cwd),
        None,
        Vec::new(),
    )?;
    let result = rt.run_file(&entry).await;
    router::set_dump_mode(false);
    result?;

    let table = router::collect_routes();
    if json {
        println!("{}", serde_json::to_string_pretty(&table)?);
    } else {
        print!(
            "{}",
            router::format_table_styled(&table, &crate::style::Style::stdout())
        );
    }
    Ok(())
}
