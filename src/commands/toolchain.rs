//! `ob install` and `ob self`.

use std::path::Path;

use anyhow::{Context, Result};
use semver::Version;

use crate::toolchain::{self, install};

/// `ob install [version] [--yes]`.
pub async fn install(cwd: &Path, version: Option<String>, yes: bool) -> Result<()> {
    let version = match version {
        Some(v) => Version::parse(v.trim().trim_start_matches('v'))
            .with_context(|| format!("'{v}' is not a version such as 0.9.8"))?,
        None if toolchain::locked_version(cwd)?.is_some() => {
            toolchain::locked_version(cwd)?.context("ob.lock has no Orbita version")?
        }
        None => {
            let req = toolchain::project_requirement(cwd)?.context(
                "no version given and this project has no [project] orbita in ob.toml: run `ob install <version>`",
            )?;
            toolchain::minimal_version(&req).context(
                "cannot tell which version to install from the pin: run `ob install <version>`",
            )?
        }
    };
    install::install(&version, yes).await.map(|_| ())
}

/// `ob self lock`: records the running version in `ob.lock`.
pub fn lock(cwd: &Path) -> Result<()> {
    let running = toolchain::running_version();
    let Some(req) = toolchain::project_requirement(cwd)? else {
        anyhow::bail!(
            "this project has no [project] orbita in ob.toml: add `orbita = \"^{running}\"` first"
        );
    };
    if !req.matches(&running) {
        anyhow::bail!("{}", toolchain::missing_message(&req, &running));
    }
    if toolchain::record_in_lock(cwd, true)? {
        println!("ob.lock now records Orbita {running}.");
    } else {
        println!("ob.lock already records Orbita {running}.");
    }
    Ok(())
}

/// `ob self list`.
pub fn list(cwd: &Path) -> Result<()> {
    let running = toolchain::running_version();
    let pin = toolchain::project_requirement(cwd)?;
    let installed = toolchain::installed();
    match toolchain::versions_dir() {
        Some(dir) => println!("Installed versions ({}):", dir.display()),
        None => println!("Installed versions:"),
    }
    if installed.is_empty() {
        println!("  (none; `ob install <version>` adds one)");
    }
    for (version, _) in &installed {
        let mut notes = Vec::new();
        if *version == running {
            notes.push("running".to_string());
        }
        if pin.as_ref().is_some_and(|r| r.matches(version)) {
            notes.push("matches the project".to_string());
        }
        let notes = if notes.is_empty() {
            String::new()
        } else {
            format!("  ({})", notes.join(", "))
        };
        println!("  {version}{notes}");
    }
    let exe = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    println!("Running: ob {running} ({exe})");
    match toolchain::locked_version(cwd) {
        Ok(Some(v)) => println!("Locked in ob.lock: {v}"),
        _ => println!("Locked in ob.lock: nothing (`ob self lock` records the running version)"),
    }
    match pin {
        Some(req) => println!("Project pin: {req}"),
        None => println!("Project pin: none (add [project] orbita = \"^{running}\" to ob.toml)"),
    }
    Ok(())
}
