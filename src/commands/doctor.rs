use std::path::Path;
use std::process::ExitCode;

use anyhow::{Context, Result};

use crate::doctor;

/// `ob doctor`: prints the checks and exits non-zero when one fails (or warns, with `--strict`).
pub async fn doctor(cwd: &Path, json: bool, strict: bool) -> Result<ExitCode> {
    // The checks use blocking database drivers, which must not run on the async runtime.
    let dir = cwd.to_path_buf();
    let checks = tokio::task::spawn_blocking(move || doctor::run_checks(&dir))
        .await
        .context("doctor checks panicked")?;
    if json {
        println!("{}", serde_json::to_string_pretty(&checks)?);
    } else {
        print!("{}", doctor::format_report(&checks));
    }
    Ok(if doctor::exit_failed(&checks, strict) {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    })
}
