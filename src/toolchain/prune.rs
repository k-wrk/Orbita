//! `ob self prune`: removes installed versions nothing needs any more.
//!
//! A version is needed when it is the running one, the newest installed one, the one a known
//! project locks in `ob.lock`, or the one a known project's pin would pick. A project becomes
//! known the first time a pinned command runs in it (`remember_project`).

use std::path::{Path, PathBuf};

use anyhow::Result;
use semver::{Version, VersionReq};

use super::{home_dir, installed};

const PROJECTS_FILE: &str = "projects";

/// What a known project asks of the toolchain.
#[derive(Debug, Clone, Default)]
pub struct Need {
    pub pin: Option<VersionReq>,
    pub locked: Option<Version>,
}

/// Writes `dir` into the list of known projects (once). Does nothing when there is no Orbita home
/// yet, and never fails the command that called it.
pub fn remember_project(dir: &Path) {
    let Some(home) = home_dir().filter(|h| h.is_dir()) else {
        return;
    };
    let Ok(dir) = dir.canonicalize() else {
        return;
    };
    let file = home.join(PROJECTS_FILE);
    let line = dir.display().to_string();
    let known = std::fs::read_to_string(&file).unwrap_or_default();
    if known.lines().any(|l| l == line) {
        return;
    }
    let mut text = known;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&line);
    text.push('\n');
    let _ = std::fs::write(file, text);
}

/// The known projects that still exist (a folder with an `ob.toml`).
pub fn known_projects() -> Vec<PathBuf> {
    let Some(home) = home_dir() else {
        return Vec::new();
    };
    std::fs::read_to_string(home.join(PROJECTS_FILE))
        .unwrap_or_default()
        .lines()
        .map(PathBuf::from)
        .filter(|p| p.join("ob.toml").is_file())
        .collect()
}

/// What each known project needs. A project whose files cannot be read counts as needing nothing
/// special; its pin is not guessed.
pub fn needs() -> Vec<Need> {
    known_projects()
        .iter()
        .map(|dir| Need {
            pin: super::project_requirement(dir).ok().flatten(),
            locked: super::locked_version(dir).ok().flatten(),
        })
        .collect()
}

/// The versions to remove. Pure, so the policy can be tested.
pub fn removals(
    installed: &[Version],
    running: &Version,
    needs: &[Need],
    keep_newest: usize,
) -> Vec<Version> {
    let mut sorted: Vec<&Version> = installed.iter().collect();
    sorted.sort();
    let mut keep: Vec<Version> = vec![running.clone()];
    keep.extend(
        sorted
            .iter()
            .rev()
            .take(keep_newest.max(1))
            .map(|v| (*v).clone()),
    );
    for need in needs {
        if let Some(locked) = &need.locked {
            keep.push(locked.clone());
        }
        if let Some(pin) = &need.pin
            && let Some(v) = sorted.iter().rev().find(|v| pin.matches(v))
        {
            keep.push((*v).clone());
        }
    }
    sorted
        .into_iter()
        .filter(|v| !keep.contains(v))
        .cloned()
        .collect()
}

/// `ob self prune [--dry-run] [--keep N] [--yes]`.
pub fn prune(dry_run: bool, keep_newest: usize, yes: bool) -> Result<()> {
    let installed = installed();
    let versions: Vec<Version> = installed.iter().map(|(v, _)| v.clone()).collect();
    let running = super::running_version();
    let doomed = removals(&versions, &running, &needs(), keep_newest);
    if doomed.is_empty() {
        println!("Nothing to remove: every installed version is in use or the newest.");
        return Ok(());
    }
    for v in &doomed {
        println!("  {v}");
    }
    if dry_run {
        println!(
            "{} version(s) would be removed (run without --dry-run to remove them).",
            doomed.len()
        );
        return Ok(());
    }
    if !yes && !super::install::confirm(&format!("Remove {} installed version(s)?", doomed.len()))?
    {
        println!("Nothing removed.");
        return Ok(());
    }
    let mut removed = 0;
    for v in &doomed {
        if let Some(dir) = super::version_binary(v).and_then(|b| b.parent().map(Path::to_path_buf))
        {
            match std::fs::symlink_metadata(&dir) {
                Ok(m) if m.file_type().is_dir() => match std::fs::remove_dir_all(&dir) {
                    Ok(()) => removed += 1,
                    Err(e) => eprintln!("could not remove {}: {e}", dir.display()),
                },
                Ok(_) => eprintln!("refusing to remove non-directory {}", dir.display()),
                Err(e) => eprintln!("could not inspect {}: {e}", dir.display()),
            }
        }
    }
    println!("Removed {removed} version(s).");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    fn pin(s: &str) -> Need {
        Need {
            pin: Some(VersionReq::parse(s).unwrap()),
            locked: None,
        }
    }

    #[test]
    fn keeps_the_running_the_newest_and_what_projects_need() {
        let all = [v("0.9.6"), v("0.9.7"), v("0.9.8"), v("0.9.9"), v("0.10.0")];
        let needs = [
            pin("^0.9.6"),
            Need {
                pin: None,
                locked: Some(v("0.9.7")),
            },
        ];
        let gone = removals(&all, &v("0.9.8"), &needs, 1);
        // 0.10.0 newest, 0.9.8 running, 0.9.9 is what ^0.9.6 picks, 0.9.7 is locked.
        assert_eq!(gone, vec![v("0.9.6")]);
    }

    #[test]
    fn with_no_projects_only_the_running_and_the_newest_stay() {
        let all = [v("0.9.6"), v("0.9.7"), v("0.9.8")];
        assert_eq!(removals(&all, &v("0.9.7"), &[], 1), vec![v("0.9.6")]);
        // --keep 2 keeps the two newest as well.
        assert!(removals(&all, &v("0.9.8"), &[], 2).contains(&v("0.9.6")));
        assert!(!removals(&all, &v("0.9.8"), &[], 2).contains(&v("0.9.7")));
    }

    #[test]
    fn keep_is_at_least_one() {
        let all = [v("1.0.0"), v("1.0.1")];
        assert_eq!(removals(&all, &v("1.0.1"), &[], 0), vec![v("1.0.0")]);
    }
}
