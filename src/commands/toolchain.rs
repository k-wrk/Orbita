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
pub fn list(cwd: &Path, json: bool) -> Result<()> {
    let running = toolchain::running_version();
    let pin = toolchain::project_requirement(cwd)?;
    let installed = toolchain::installed();
    let exe = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let locked = toolchain::locked_version(cwd).ok().flatten();
    if json {
        let versions: Vec<_> = installed
            .iter()
            .map(|(v, _)| {
                serde_json::json!({
                    "version": v.to_string(),
                    "running": *v == running,
                    "matches_project": pin.as_ref().is_some_and(|r| r.matches(v)),
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::json!({
                "installed": versions,
                "running": { "version": running.to_string(), "path": exe },
                "locked": locked.map(|v| v.to_string()),
                "project_pin": pin.map(|r| r.to_string()),
            })
        );
        return Ok(());
    }
    let st = crate::style::Style::stdout();
    match toolchain::versions_dir() {
        Some(dir) => println!(
            "{} {}",
            st.bold("Installed versions"),
            st.dim(format!("({}):", dir.display()))
        ),
        None => println!("{}", st.bold("Installed versions:")),
    }
    if installed.is_empty() {
        println!(
            "  {}",
            crate::style::hint("(none; `ob install <version>` adds one)")
        );
    }
    for (version, _) in &installed {
        let mut notes = Vec::new();
        if *version == running {
            notes.push(st.bold_green("running"));
        }
        if pin.as_ref().is_some_and(|r| r.matches(version)) {
            notes.push(st.cyan("matches the project"));
        }
        let notes = if notes.is_empty() {
            String::new()
        } else {
            format!("  ({})", notes.join(", "))
        };
        println!("  {}{notes}", st.bold(version));
    }
    println!(
        "{} ob {running} {}",
        st.bold("Running:"),
        st.dim(format!("({exe})"))
    );
    match locked {
        Some(v) => println!("{} {v}", st.bold("Locked in ob.lock:")),
        None => println!(
            "{} {}",
            st.bold("Locked in ob.lock:"),
            crate::style::hint("nothing (`ob self lock` records the running version)")
        ),
    }
    match pin {
        Some(req) => println!("{} {req}", st.bold("Project pin:")),
        None => println!(
            "{} {}",
            st.bold("Project pin:"),
            crate::style::hint(format!(
                "none (add [project] orbita = \"^{running}\" to ob.toml)"
            ))
        ),
    }
    Ok(())
}
