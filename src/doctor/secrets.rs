//! Checks about secret files: committed, git-ignored, and readable by an agent.

use std::path::Path;

use super::Check;

/// Local secrets must not be committed.
pub(super) fn check_gitignore(dir: &Path) -> Vec<Check> {
    if !dir.join(".git").exists() && !dir.join(".gitignore").is_file() {
        return Vec::new();
    }
    let ignore = std::fs::read_to_string(dir.join(".gitignore")).unwrap_or_default();
    let ignored = |name: &str| {
        ignore.lines().map(str::trim).any(|l| {
            l == name
                || l == format!("/{name}")
                || (l.ends_with('*') && name.starts_with(l.trim_end_matches('*')) && !l.is_empty())
        })
    };
    let mut leaks = Vec::new();
    for secret in [".env", "config.local.toml", "storage/.app_secret"] {
        if dir.join(secret).exists() && !ignored(secret) {
            leaks.push(secret);
        }
    }
    let tracked = tracked_secrets(dir);
    if !tracked.is_empty() {
        // Ignoring a file does not untrack it: what is already committed stays in the history.
        vec![Check::warn(
            "secrets",
            format!(
                "{} tracked by git: `git rm --cached` it and rotate what it holds (the history keeps it)",
                tracked.join(", ")
            ),
        )]
    } else if leaks.is_empty() {
        vec![Check::ok(
            "secrets",
            "local secret files are git-ignored (or absent)",
        )]
    } else {
        vec![Check::warn(
            "secrets",
            format!("{} exist(s) but are not in .gitignore", leaks.join(", ")),
        )]
    }
}

/// The local secret files that git already tracks (asked of `git`; none when it is absent or this is no repository).
fn tracked_secrets(dir: &Path) -> Vec<&'static str> {
    const SECRETS: [&str; 3] = [".env", "config.local.toml", "storage/.app_secret"];
    if !dir.join(".git").exists() {
        return Vec::new();
    }
    let Ok(out) = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["ls-files", "--"])
        .args(SECRETS)
        .output()
    else {
        return Vec::new();
    };
    let listed = String::from_utf8_lossy(&out.stdout);
    SECRETS
        .into_iter()
        .filter(|s| listed.lines().any(|l| l.trim() == *s))
        .collect()
}

/// A project that talks to agents (`AGENTS.md` or `.agents/`) and keeps a secret file should tell the
/// agent to leave it alone: some ignore file must name it.
pub(super) fn check_agent_ignore(dir: &Path) -> Vec<Check> {
    if !dir.join("AGENTS.md").is_file() && !dir.join(".agents").is_dir() {
        return Vec::new();
    }
    let present: Vec<&str> = [".env", "config.local.toml"]
        .into_iter()
        .filter(|f| dir.join(f).exists())
        .collect();
    if present.is_empty() {
        return Vec::new();
    }
    let covered = |file: &str| {
        [
            ".geminiignore",
            ".aiderignore",
            ".cursorignore",
            ".codeiumignore",
        ]
        .iter()
        .filter_map(|i| std::fs::read_to_string(dir.join(i)).ok())
        .any(|t| {
            t.lines()
                .map(str::trim)
                .any(|l| l == file || l == format!("{file}.*") || l == ".env.*")
        })
    };
    let open: Vec<&str> = present.into_iter().filter(|f| !covered(f)).collect();
    if open.is_empty() {
        vec![Check::ok(
            "agent ignore",
            "secret files are named in an agent ignore file",
        )]
    } else {
        vec![Check::warn(
            "agent ignore",
            format!(
                "{} can be read by an agent: run `ob agent ignore`",
                open.join(", ")
            ),
        )]
    }
}
