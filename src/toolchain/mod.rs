//! Per-project Orbita versions.
//!
//! A project pins the runtime it needs in `ob.toml`:
//!
//! ```toml
//! [project]
//! orbita = "^0.9.8"
//! ```
//!
//! Every `ob` binary is also the launcher. When the running version does not satisfy the pin, it
//! hands the command over to an installed version that does (`~/.orbita/versions/<version>/ob`),
//! or stops with the command that installs one. Nothing is downloaded unless the person runs
//! `ob install`.

pub mod archive;
pub mod install;
pub mod prune;
pub mod upgrade;

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use semver::{Comparator, Op, Version, VersionReq};

use crate::manifest::Manifest;

/// Overrides the folder that holds the installed versions (default `~/.orbita`).
pub const HOME_ENV: &str = "ORBITA_HOME";
/// Set for scripts and child processes: the `ob` binary that is running.
pub const BIN_ENV: &str = "OB_BIN";
/// Set on a hand-over, so a binary that still does not satisfy the pin stops instead of looping.
pub const GUARD_ENV: &str = "OB_DISPATCHED";

/// The version of the running binary.
pub fn running_version() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("the crate version is valid semver")
}

/// The pin `ob init` writes: the running version, compatible updates allowed.
pub fn default_pin() -> String {
    format!("^{}", env!("CARGO_PKG_VERSION"))
}

pub fn binary_name() -> &'static str {
    if cfg!(windows) { "ob.exe" } else { "ob" }
}

/// The folder that holds `versions/`.
pub fn home_dir() -> Option<PathBuf> {
    match std::env::var_os(HOME_ENV) {
        Some(p) if !p.is_empty() => Some(PathBuf::from(p)),
        _ => dirs::home_dir().map(|h| h.join(".orbita")),
    }
}

pub fn versions_dir() -> Option<PathBuf> {
    home_dir().map(|h| h.join("versions"))
}

pub fn version_binary(version: &Version) -> Option<PathBuf> {
    versions_dir().map(|d| d.join(version.to_string()).join(binary_name()))
}

/// Installed versions, oldest first. A folder counts only when it holds the binary.
pub fn installed() -> Vec<(Version, PathBuf)> {
    let Some(dir) = versions_dir() else {
        return Vec::new();
    };
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<(Version, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let version = Version::parse(&e.file_name().to_string_lossy()).ok()?;
            let bin = e.path().join(binary_name());
            bin.is_file().then_some((version, bin))
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Parses the `orbita` value of `[project]`. A bare `0.9.8` means `^0.9.8`, as in Cargo.
pub fn parse_requirement(raw: &str) -> Result<VersionReq> {
    VersionReq::parse(raw.trim()).with_context(|| {
        format!(
            "invalid [project] orbita = \"{raw}\" in ob.toml (use a version requirement such as \"^0.9.8\" or \"=0.9.8\")"
        )
    })
}

/// The pin of the project in `dir`, if it has one.
pub fn project_requirement(dir: &Path) -> Result<Option<VersionReq>> {
    let Some(manifest) = Manifest::load_optional(dir).map_err(|e| anyhow::anyhow!("{e}"))? else {
        return Ok(None);
    };
    match manifest.project.and_then(|p| p.orbita) {
        Some(raw) => parse_requirement(&raw).map(Some),
        None => Ok(None),
    }
}

/// The lowest version a requirement accepts: what `ob install` fetches when no version is given.
pub fn minimal_version(req: &VersionReq) -> Option<Version> {
    let c: &Comparator = req.comparators.iter().find(|c| {
        matches!(
            c.op,
            Op::Exact | Op::Caret | Op::Tilde | Op::GreaterEq | Op::Wildcard
        )
    })?;
    Some(Version::new(
        c.major,
        c.minor.unwrap_or(0),
        c.patch.unwrap_or(0),
    ))
}

#[derive(Debug, PartialEq, Eq)]
pub enum Plan {
    /// Run in this process.
    Run,
    /// Hand the command over to this installed binary.
    Dispatch(Version, PathBuf),
    /// No installed version satisfies the pin.
    Missing,
}

/// What to do for a project that pins `req`. Pure, so it can be tested without a filesystem.
pub fn plan(req: Option<&VersionReq>, running: &Version, installed: &[(Version, PathBuf)]) -> Plan {
    let Some(req) = req else {
        return Plan::Run;
    };
    if req.matches(running) {
        return Plan::Run;
    }
    installed
        .iter()
        .rev()
        .find(|(v, _)| req.matches(v))
        .map(|(v, p)| Plan::Dispatch(v.clone(), p.clone()))
        .unwrap_or(Plan::Missing)
}

/// What `ob.lock` says about the Orbita version of the project at `dir`.
pub fn locked_version(dir: &Path) -> Result<Option<Version>> {
    Ok(crate::lockfile::Lockfile::load_or_default(dir)?.orbita_version())
}

/// Records the running version in `ob.lock` (`[orbita] version`). Without `overwrite` an existing
/// entry is kept. Returns whether the file changed. A project with no pin is left alone.
pub fn record_in_lock(dir: &Path, overwrite: bool) -> Result<bool> {
    use crate::lockfile::{LockedOrbita, Lockfile};
    if project_requirement(dir)?.is_none() {
        return Ok(false);
    }
    let mut lock = Lockfile::load_or_default(dir)?;
    let running = running_version().to_string();
    if lock
        .orbita
        .as_ref()
        .is_some_and(|o| !overwrite || o.version == running)
    {
        return Ok(false);
    }
    lock.orbita = Some(LockedOrbita { version: running });
    lock.save(dir)?;
    Ok(true)
}

/// The message for a pin nothing satisfies.
pub fn missing_message(req: &VersionReq, running: &Version) -> String {
    let install = minimal_version(req)
        .map(|v| format!("ob install {v}"))
        .unwrap_or_else(|| "ob install <version>".to_string());
    format!(
        "this project needs Orbita {req} ([project] orbita in ob.toml), but this is ob {running} and no installed version matches\n  install one with: {install}\n  list the installed versions with: ob self list"
    )
}

/// Hands the command to the version the project pins, when this binary is not one.
///
/// Returns `Ok(())` when the command should run here. On Unix a hand-over replaces the process
/// and never returns; on Windows it waits for the child and exits with its code. With
/// `allow_missing`, a pin nothing satisfies is not an error (`ob doctor` reports it instead).
pub fn dispatch_if_needed(dir: &Path, allow_missing: bool) -> Result<()> {
    let req = project_requirement(dir)?;
    if req.is_some() {
        prune::remember_project(dir);
    }
    let running = running_version();
    match plan(req.as_ref(), &running, &installed()) {
        Plan::Run => Ok(()),
        Plan::Missing if allow_missing => Ok(()),
        Plan::Missing => bail!(
            "{}",
            missing_message(
                req.as_ref().expect("a plan other than Run has a pin"),
                &running
            )
        ),
        Plan::Dispatch(version, bin) => {
            if std::env::var(GUARD_ENV).ok().as_deref() == Some(&version.to_string()) {
                bail!(
                    "ob {version} was started to satisfy the pin of this project, but it hands the command over again (check {})",
                    bin.display()
                );
            }
            hand_over(&version, &bin)
        }
    }
}

fn hand_over(version: &Version, bin: &Path) -> Result<()> {
    let mut cmd = std::process::Command::new(bin);
    cmd.args(std::env::args_os().skip(1))
        .env(BIN_ENV, bin)
        .env(GUARD_ENV, version.to_string());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = cmd.exec();
        bail!("could not start ob {version} ({}): {err}", bin.display())
    }
    #[cfg(not(unix))]
    {
        let status = cmd
            .status()
            .with_context(|| format!("could not start ob {version} ({})", bin.display()))?;
        std::process::exit(status.code().unwrap_or(1));
    }
}

/// The folder to put at the front of `PATH` for scripts, so `ob` in a script is this binary.
pub fn script_path_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let name = exe.file_name()?.to_string_lossy().to_lowercase();
    (name == "ob" || name == "ob.exe")
        .then(|| exe.parent().map(Path::to_path_buf))
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }
    fn inst(list: &[&str]) -> Vec<(Version, PathBuf)> {
        list.iter()
            .map(|s| (v(s), PathBuf::from(format!("/x/{s}/ob"))))
            .collect()
    }

    #[test]
    fn a_project_without_a_pin_runs_here() {
        assert_eq!(plan(None, &v("0.9.7"), &[]), Plan::Run);
    }

    #[test]
    fn a_satisfied_pin_runs_here_even_when_others_are_installed() {
        let req = parse_requirement("^0.9.8").unwrap();
        assert_eq!(plan(Some(&req), &v("0.9.9"), &inst(&["0.9.8"])), Plan::Run);
    }

    #[test]
    fn caret_on_a_zero_major_stops_at_the_next_minor() {
        let req = parse_requirement("0.9.8").unwrap();
        assert!(req.matches(&v("0.9.12")));
        assert!(!req.matches(&v("0.10.0")));
        assert!(!req.matches(&v("0.9.7")));
    }

    #[test]
    fn an_unsatisfied_pin_goes_to_the_highest_installed_match() {
        let req = parse_requirement("^0.9.8").unwrap();
        let list = inst(&["0.9.7", "0.9.8", "0.9.10", "0.10.0"]);
        match plan(Some(&req), &v("0.9.7"), &list) {
            Plan::Dispatch(version, _) => assert_eq!(version, v("0.9.10")),
            other => panic!("unexpected plan {other:?}"),
        }
    }

    #[test]
    fn an_unsatisfied_pin_with_nothing_installed_is_missing() {
        let req = parse_requirement("=0.9.8").unwrap();
        assert_eq!(
            plan(Some(&req), &v("0.9.7"), &inst(&["0.9.7"])),
            Plan::Missing
        );
    }

    #[test]
    fn the_install_hint_names_the_lowest_version_of_the_pin() {
        let req = parse_requirement("^0.9.8").unwrap();
        assert_eq!(minimal_version(&req), Some(v("0.9.8")));
        assert!(missing_message(&req, &v("0.9.7")).contains("ob install 0.9.8"));
        let tilde = parse_requirement("~1.2").unwrap();
        assert_eq!(minimal_version(&tilde), Some(v("1.2.0")));
    }

    #[test]
    fn a_bad_pin_names_the_file_and_the_accepted_forms() {
        let err = parse_requirement("latest").unwrap_err().to_string();
        assert!(err.contains("ob.toml") && err.contains("^0.9.8"), "{err}");
    }
}
