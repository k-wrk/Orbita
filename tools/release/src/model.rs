//! What the release panel knows, without touching git, GitHub or the terminal: the steps, the
//! checks that gate them and the parsing of what `gh` prints. Everything here is unit tested.

use std::collections::BTreeSet;

pub const REPO: &str = "k-wrk/Orbita";

/// What kind of step it is: it decides whether the panel asks before running it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// Changes nothing outside this machine.
    Local,
    /// Pushes, tags or publishes: asks first, every time.
    Outward,
    /// Polls GitHub until a workflow ends.
    Wait,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    Pending,
    Running,
    Done,
    Failed,
}

pub struct Step {
    pub name: &'static str,
    pub kind: Kind,
    pub status: Status,
    pub log: Vec<String>,
}

/// The steps, in order, for `version` on `branch`.
pub fn steps() -> Vec<Step> {
    let s = |name, kind| Step {
        name,
        kind,
        status: Status::Pending,
        log: Vec::new(),
    };
    vec![
        s("Checks", Kind::Local),
        s("Push the branch", Kind::Outward),
        s("CI on the branch", Kind::Wait),
        s("Push to main", Kind::Outward),
        s("CI on main", Kind::Wait),
        s("Tag", Kind::Outward),
        s("GitHub release", Kind::Outward),
        s("Binaries", Kind::Wait),
        s("Verify", Kind::Local),
    ]
}

/// The commands of a step (each one a list of arguments), or none for a step that polls or verifies.
pub fn commands(step: usize, version: &str, branch: &str, notes: &str) -> Vec<Vec<String>> {
    let v = |a: &[&str]| a.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let tag = format!("v{version}");
    match step {
        0 => vec![
            v(&["cargo", "fmt", "--check"]),
            v(&[
                "cargo", "clippy", "--lib", "--bins", "--tests", "--", "-D", "warnings",
            ]),
            v(&[
                "cargo",
                "test",
                "--lib",
                "--bins",
                "--tests",
                "--no-fail-fast",
            ]),
            v(&["./scripts/size_report.sh"]),
        ],
        1 => vec![v(&["git", "push", "origin", branch])],
        3 => vec![v(&["git", "push", "origin", &format!("{branch}:main")])],
        5 => vec![
            v(&["git", "tag", "-a", &tag, "-m", &tag]),
            v(&["git", "push", "origin", &format!("refs/tags/{tag}")]),
        ],
        6 => vec![v(&[
            "gh",
            "release",
            "create",
            &tag,
            "--repo",
            REPO,
            "--title",
            &tag,
            "--notes-file",
            notes,
        ])],
        _ => Vec::new(),
    }
}

/// The branch must be `release-<version>`: the panel refuses to publish anything else.
pub fn branch_matches(branch: &str, version: &str) -> bool {
    branch == format!("release-{version}")
}

/// The version of `Cargo.toml`'s `[package]`.
pub fn package_version(cargo_toml: &str) -> Option<String> {
    cargo_toml
        .lines()
        .find_map(|l| l.strip_prefix("version = \""))
        .and_then(|rest| rest.strip_suffix('"'))
        .map(str::to_string)
}

/// The text of the `## [version]` section of a changelog, without its heading.
pub fn changelog_notes(changelog: &str, version: &str) -> Option<String> {
    let head = format!("## [{version}]");
    let mut out = Vec::new();
    let mut inside = false;
    for line in changelog.lines() {
        if line.starts_with("## [") {
            if inside {
                break;
            }
            inside = line.starts_with(&head);
            continue;
        }
        if inside {
            out.push(line);
        }
    }
    let text = out.join("\n").trim().to_string();
    Some(text).filter(|t| !t.is_empty())
}

/// What a workflow run is doing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    Waiting,
    Success,
    Failure,
}

pub fn outcome(status: &str, conclusion: &str) -> Outcome {
    match (status, conclusion) {
        ("completed", "success") => Outcome::Success,
        ("completed", _) => Outcome::Failure,
        _ => Outcome::Waiting,
    }
}

pub struct Run {
    pub id: u64,
    pub status: String,
    pub conclusion: String,
}

/// The run named `name` for the commit `sha` in the output of `gh run list --json ...`.
pub fn pick_run(list_json: &str, name: &str, sha: &str) -> Option<Run> {
    let v: serde_json::Value = serde_json::from_str(list_json).ok()?;
    v.as_array()?.iter().find_map(|r| {
        let same = r["name"].as_str() == Some(name)
            && r["headSha"]
                .as_str()
                .is_some_and(|s| s.starts_with(sha) || sha.starts_with(s));
        same.then(|| Run {
            id: r["databaseId"].as_u64().unwrap_or(0),
            status: r["status"].as_str().unwrap_or("").to_string(),
            conclusion: r["conclusion"].as_str().unwrap_or("").to_string(),
        })
    })
}

/// `name  status:conclusion` for each job in the output of `gh run view --json jobs`.
pub fn jobs_summary(view_json: &str) -> Vec<(String, Outcome)> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(view_json) else {
        return Vec::new();
    };
    v["jobs"]
        .as_array()
        .map(|jobs| {
            jobs.iter()
                .map(|j| {
                    (
                        j["name"].as_str().unwrap_or("?").to_string(),
                        outcome(
                            j["status"].as_str().unwrap_or(""),
                            j["conclusion"].as_str().unwrap_or(""),
                        ),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The seven archives, each with its `.sha256`, and `SHA256SUMS`.
pub fn assets_ok(names: &[String]) -> Result<(), String> {
    let have: BTreeSet<&str> = names.iter().map(String::as_str).collect();
    let archives = [
        "ob-linux-x64.tar.gz",
        "ob-linux-x64-musl.tar.gz",
        "ob-linux-arm64.tar.gz",
        "ob-macos-x64.tar.gz",
        "ob-macos-arm64.tar.gz",
        "ob-windows-x64.zip",
        "ob-windows-arm64.zip",
    ];
    let mut missing = Vec::new();
    for a in archives {
        if !have.contains(a) {
            missing.push(a.to_string());
        }
        let sum = format!("{a}.sha256");
        if !have.contains(sum.as_str()) {
            missing.push(sum);
        }
    }
    if !have.contains("SHA256SUMS") {
        missing.push("SHA256SUMS".to_string());
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!("missing from the release: {}", missing.join(", ")))
    }
}

/// How often the status view asks GitHub again, unless `--interval` says otherwise.
pub const DEFAULT_INTERVAL: std::time::Duration = std::time::Duration::from_secs(300);

/// Reads `30s`, `5m`, `1h` (a bare number is seconds). Under 5 seconds is refused, so GitHub is not hammered.
pub fn parse_interval(text: &str) -> Result<std::time::Duration, String> {
    let t = text.trim();
    let (num, unit) = match t.char_indices().find(|(_, c)| !c.is_ascii_digit()) {
        Some((i, _)) => t.split_at(i),
        None => (t, "s"),
    };
    let n: u64 = num
        .parse()
        .map_err(|_| format!("`{text}` is not a time: use 30s, 5m or 1h"))?;
    let secs = match unit {
        "s" => n,
        "m" => n * 60,
        "h" => n * 3600,
        _ => return Err(format!("`{text}` is not a time: use 30s, 5m or 1h")),
    };
    if secs < 5 {
        return Err("the interval must be at least 5s".to_string());
    }
    Ok(std::time::Duration::from_secs(secs))
}

/// `300s` as `5m`, `90s` as `90s`: the shortest exact unit.
pub fn show_interval(d: std::time::Duration) -> String {
    let s = d.as_secs();
    if s.is_multiple_of(3600) {
        format!("{}h", s / 3600)
    } else if s.is_multiple_of(60) {
        format!("{}m", s / 60)
    } else {
        format!("{s}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_steps_ask_before_anything_leaves_the_machine() {
        let kinds: Vec<(&str, Kind)> = steps().iter().map(|s| (s.name, s.kind)).collect();
        for name in ["Push the branch", "Push to main", "Tag", "GitHub release"] {
            assert!(kinds.contains(&(name, Kind::Outward)), "{name}");
        }
        assert_eq!(kinds.first(), Some(&("Checks", Kind::Local)));
        // Nothing outward comes before the checks.
        let first_outward = kinds.iter().position(|(_, k)| *k == Kind::Outward).unwrap();
        assert!(first_outward > 0);
    }

    #[test]
    fn commands_name_the_branch_the_tag_and_never_force() {
        let all: Vec<String> = (0..9)
            .flat_map(|i| commands(i, "0.9.20", "release-0.9.20", "n.md"))
            .map(|c| c.join(" "))
            .collect();
        assert!(all.contains(&"git push origin release-0.9.20".to_string()));
        assert!(all.contains(&"git push origin release-0.9.20:main".to_string()));
        assert!(all.contains(&"git push origin refs/tags/v0.9.20".to_string()));
        assert!(all.iter().any(|c| c.contains("--title v0.9.20")));
        assert!(
            all.iter()
                .all(|c| !c.contains("--force") && !c.contains(" -f "))
        );
    }

    #[test]
    fn only_the_release_branch_of_the_version_is_accepted() {
        assert!(branch_matches("release-0.9.20", "0.9.20"));
        assert!(!branch_matches("main", "0.9.20"));
        assert!(!branch_matches("release-0.9.19", "0.9.20"));
    }

    #[test]
    fn the_version_and_the_notes_come_from_the_files() {
        let toml = "[package]\nname = \"x\"\nversion = \"0.9.19\"\n[dependencies]\nfoo = { version = \"1\" }\n";
        assert_eq!(package_version(toml).as_deref(), Some("0.9.19"));
        let log = "# Changelog\n\n## [Unreleased]\n\n## [0.9.19] - 2026-12-16\n\n### Added\n\n- A.\n\n## [0.9.17] - x\n\n- B.\n";
        assert_eq!(changelog_notes(log, "0.9.19").unwrap(), "### Added\n\n- A.");
        assert_eq!(changelog_notes(log, "0.9.17").unwrap(), "- B.");
        assert!(changelog_notes(log, "9.9.9").is_none());
        assert!(
            changelog_notes(log, "0.9.1").is_none(),
            "a prefix is not the version"
        );
    }

    #[test]
    fn a_run_is_found_by_name_and_commit() {
        let json = r#"[{"databaseId":1,"name":"CI","status":"completed","conclusion":"failure","headSha":"aaa111"},
                       {"databaseId":2,"name":"CI","status":"in_progress","conclusion":"","headSha":"bbb222"},
                       {"databaseId":3,"name":"Deploy Orbita Docs","status":"completed","conclusion":"success","headSha":"bbb222"}]"#;
        let r = pick_run(json, "CI", "bbb222").unwrap();
        assert_eq!(r.id, 2);
        assert_eq!(outcome(&r.status, &r.conclusion), Outcome::Waiting);
        assert_eq!(pick_run(json, "CI", "aaa111").map(|r| r.id), Some(1));
        assert!(pick_run(json, "CI", "ccc333").is_none());
        assert!(pick_run("not json", "CI", "x").is_none());
    }

    #[test]
    fn outcomes_and_job_summaries() {
        assert_eq!(outcome("completed", "success"), Outcome::Success);
        assert_eq!(outcome("completed", "cancelled"), Outcome::Failure);
        assert_eq!(outcome("queued", ""), Outcome::Waiting);
        let jobs = jobs_summary(
            r#"{"jobs":[{"name":"test","status":"completed","conclusion":"success"},{"name":"fuzz","status":"in_progress","conclusion":""}]}"#,
        );
        assert_eq!(jobs[0], ("test".to_string(), Outcome::Success));
        assert_eq!(jobs[1], ("fuzz".to_string(), Outcome::Waiting));
    }

    #[test]
    fn a_release_needs_seven_archives_their_checksums_and_the_sums_file() {
        let mut names: Vec<String> = [
            "ob-linux-x64.tar.gz",
            "ob-linux-x64-musl.tar.gz",
            "ob-linux-arm64.tar.gz",
            "ob-macos-x64.tar.gz",
            "ob-macos-arm64.tar.gz",
            "ob-windows-x64.zip",
            "ob-windows-arm64.zip",
        ]
        .iter()
        .flat_map(|a| [a.to_string(), format!("{a}.sha256")])
        .collect();
        let err = assets_ok(&names).unwrap_err();
        assert!(err.contains("SHA256SUMS"), "{err}");
        names.push("SHA256SUMS".into());
        assert!(assets_ok(&names).is_ok());
        names.retain(|n| n != "ob-macos-arm64.tar.gz");
        assert!(
            assets_ok(&names)
                .unwrap_err()
                .contains("ob-macos-arm64.tar.gz")
        );
    }

    #[test]
    fn the_interval_is_read_with_units_and_refuses_nonsense() {
        use std::time::Duration;
        assert_eq!(parse_interval("30s"), Ok(Duration::from_secs(30)));
        assert_eq!(parse_interval("5m"), Ok(Duration::from_secs(300)));
        assert_eq!(parse_interval("1h"), Ok(Duration::from_secs(3600)));
        assert_eq!(parse_interval("45"), Ok(Duration::from_secs(45)));
        assert!(parse_interval("2s").is_err() && parse_interval("0m").is_err());
        assert!(
            parse_interval("abc").is_err()
                && parse_interval("5x").is_err()
                && parse_interval("").is_err()
        );
        assert_eq!(show_interval(DEFAULT_INTERVAL), "5m");
        assert_eq!(show_interval(Duration::from_secs(90)), "90s");
        assert_eq!(show_interval(Duration::from_secs(7200)), "2h");
    }
}
