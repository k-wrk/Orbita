//! `ob upgrade`: moves a project to a newer Orbita and says what it breaks on the way.
//!
//! The release notes of every GitHub release are the CHANGELOG section of that version, so the
//! BREAKING entries between two versions are read from them: a heading with the word BREAKING and
//! the bullets under it.

use std::path::Path;

use anyhow::{Context, Result, bail};
use semver::Version;
use serde::Deserialize;

use super::install::{confirm, http_client, install};

/// Where the list of releases comes from. `ORBITA_RELEASES_API` replaces it (a mirror, or a test).
pub const DEFAULT_RELEASES_API: &str =
    "https://api.github.com/repos/k-wrk/Orbita/releases?per_page=100";
pub const RELEASES_API_ENV: &str = "ORBITA_RELEASES_API";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    pub body: String,
}

#[derive(Deserialize)]
struct RawRelease {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

/// The stable releases in a GitHub releases listing, newest first.
pub fn parse_releases(json: &str) -> Result<Vec<Release>> {
    let raw: Vec<RawRelease> =
        serde_json::from_str(json).context("the list of releases is not the JSON GitHub sends")?;
    let mut out: Vec<Release> = raw
        .into_iter()
        .filter(|r| !r.draft && !r.prerelease)
        .filter_map(|r| {
            let version = Version::parse(r.tag_name.trim_start_matches('v')).ok()?;
            Some(Release {
                version,
                body: r.body.unwrap_or_default(),
            })
        })
        .collect();
    out.sort_by(|a, b| b.version.cmp(&a.version));
    Ok(out)
}

/// The BREAKING sections of one release body: each is the heading and its bullets, as written.
pub fn breaking_sections(body: &str) -> Vec<String> {
    let mut sections: Vec<String> = Vec::new();
    let mut current: Option<String> = None;
    for line in body.lines() {
        if line.starts_with('#') {
            if let Some(done) = current.take() {
                sections.push(done.trim_end().to_string());
            }
            if line.to_uppercase().contains("BREAKING") {
                current = Some(format!("{}\n", line.trim_start_matches('#').trim()));
            }
        } else if let Some(cur) = current.as_mut() {
            cur.push_str(line);
            cur.push('\n');
        }
    }
    if let Some(done) = current {
        sections.push(done.trim_end().to_string());
    }
    sections
}

/// The BREAKING sections of every release after `from` up to and including `to`, oldest first.
pub fn breaking_between(
    releases: &[Release],
    from: &Version,
    to: &Version,
) -> Vec<(Version, Vec<String>)> {
    let mut out: Vec<(Version, Vec<String>)> = releases
        .iter()
        .filter(|r| r.version > *from && r.version <= *to)
        .map(|r| (r.version.clone(), breaking_sections(&r.body)))
        .filter(|(_, s)| !s.is_empty())
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// `text` with the `orbita = "..."` line of `[project]` set to `pin`. `None` when there is no such line.
pub fn set_pin(text: &str, pin: &str) -> Option<String> {
    let mut in_project = false;
    let mut done = false;
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let t = line.trim();
        if t.starts_with('[') {
            in_project = t == "[project]";
        }
        if in_project && !done && t.starts_with("orbita") && t.contains('=') {
            let indent = &line[..line.len() - line.trim_start().len()];
            let newline = if line.ends_with('\n') { "\n" } else { "" };
            out.push_str(&format!("{indent}orbita = \"{pin}\"{newline}"));
            done = true;
        } else {
            out.push_str(line);
        }
    }
    done.then_some(out)
}

async fn releases() -> Result<Vec<Release>> {
    let url = std::env::var(RELEASES_API_ENV)
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_RELEASES_API.to_string());
    super::install::validate_release_url(&url)?;
    let client = http_client()?;
    let resp = client
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .with_context(|| format!("could not list the releases at {url}"))?;
    if !resp.status().is_success() {
        bail!(
            "could not list the releases at {url}: HTTP {}",
            resp.status()
        );
    }
    parse_releases(&resp.text().await?)
}

/// `ob upgrade [--to V] [--check] [--yes]`.
pub async fn upgrade(cwd: &Path, to: Option<String>, check: bool, yes: bool) -> Result<()> {
    let running = super::running_version();
    let current = super::locked_version(cwd)?.unwrap_or_else(|| running.clone());
    let all = releases().await?;
    let target = match to {
        Some(v) => Version::parse(v.trim().trim_start_matches('v'))
            .with_context(|| format!("'{v}' is not a version such as 0.9.10"))?,
        None => all
            .first()
            .map(|r| r.version.clone())
            .context("the list of releases is empty")?,
    };
    if target <= current {
        println!(
            "{}",
            crate::style::Style::stdout().green(format!(
                "Orbita {current} is already the newest (latest release: {target})."
            ))
        );
        return Ok(());
    }
    let st = crate::style::Style::stdout();
    println!(
        "{} {} {}",
        st.bold("Orbita"),
        st.dim(&current),
        st.bold_green(format!("-> {target}"))
    );
    let breaking = breaking_between(&all, &current, &target);
    if breaking.is_empty() {
        println!(
            "\n{}",
            st.green("No BREAKING entries between these versions.")
        );
    } else {
        println!("\n{}", st.bold_yellow("BREAKING entries on the way:"));
        for (version, sections) in &breaking {
            for s in sections {
                println!("\n{} {s}", st.bold_red(format!("[{version}]")));
            }
        }
    }
    if check {
        println!("\nRun `ob upgrade` without --check to install {target} and update this project.");
        return Ok(());
    }
    if !yes
        && !confirm(&format!(
            "\nInstall Orbita {target} and move this project to it?"
        ))?
    {
        println!("Nothing changed.");
        return Ok(());
    }
    install(&target, true).await?;
    update_project(cwd, &target)?;
    println!(
        "\nNext: run `ob doctor` and `ob test`, read UPGRADE.md for {target}, and run `ob agent skills` to see how the agent skills of this project differ from the new ones."
    );
    Ok(())
}

/// Points the project at `target`: the pin in `ob.toml` (when it has one) and `ob.lock`.
fn update_project(cwd: &Path, target: &Version) -> Result<()> {
    let manifest = cwd.join("ob.toml");
    let Ok(text) = std::fs::read_to_string(&manifest) else {
        return Ok(());
    };
    if super::project_requirement(cwd)?.is_none() {
        println!(
            "This project has no [project] orbita in ob.toml; add `orbita = \"^{target}\"` to pin it."
        );
        return Ok(());
    }
    if let Some(new) = set_pin(&text, &format!("^{target}")) {
        std::fs::write(&manifest, new)?;
        println!("ob.toml: [project] orbita = \"^{target}\"");
    }
    let mut lock = crate::lockfile::Lockfile::load_or_default(cwd)?;
    lock.orbita = Some(crate::lockfile::LockedOrbita {
        version: target.to_string(),
    });
    lock.save(cwd)?;
    println!("ob.lock: [orbita] version = \"{target}\"");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    const NOTES_96: &str = "*Milestone.*\n\n### Added\n\n- A thing.\n\n### Changed (BREAKING for jobs already waiting)\n\n- Jobs now carry an envelope.\n- Old ones are re-queued.\n\n### Fixed\n\n- A bug.\n";

    #[test]
    fn only_breaking_headings_are_reported_with_their_bullets() {
        let s = breaking_sections(NOTES_96);
        assert_eq!(s.len(), 1);
        assert!(
            s[0].starts_with("Changed (BREAKING for jobs already waiting)"),
            "{s:?}"
        );
        assert!(s[0].contains("envelope") && s[0].contains("re-queued"));
        assert!(!s[0].contains("A bug"));
        assert!(breaking_sections("### Added\n\n- x\n").is_empty());
    }

    #[test]
    fn releases_between_two_versions_are_reported_oldest_first() {
        let json = r####"[
          {"tag_name":"v0.9.7","body":"### Changed (BREAKING)\n\n- seven\n"},
          {"tag_name":"v0.9.6","body":"### Changed (BREAKING x)\n\n- six\n"},
          {"tag_name":"v0.9.5","body":"### Changed (BREAKING)\n\n- five\n"},
          {"tag_name":"v0.9.8-rc.1","prerelease":true,"body":"### Changed (BREAKING)\n\n- rc\n"},
          {"tag_name":"nightly","body":""},
          {"tag_name":"v0.9.9","draft":true,"body":""}
        ]"####;
        let all = parse_releases(json).unwrap();
        assert_eq!(all[0].version, v("0.9.7"));
        let got = breaking_between(&all, &v("0.9.5"), &v("0.9.7"));
        let versions: Vec<_> = got.iter().map(|(v, _)| v.to_string()).collect();
        assert_eq!(versions, ["0.9.6", "0.9.7"]);
    }

    #[test]
    fn the_pin_line_of_project_is_rewritten_and_nothing_else() {
        let text = "[package]\nname = \"a\"\norbita = \"keep\"\n\n[project]\norbita = \"^0.9.8\"\n\n[scripts]\ndev = \"x\"\n";
        let out = set_pin(text, "^0.9.10").unwrap();
        assert!(out.contains("[project]\norbita = \"^0.9.10\"\n"), "{out}");
        assert!(out.contains("orbita = \"keep\""));
        assert!(set_pin("[package]\nname = \"a\"\n", "^1").is_none());
    }
}
