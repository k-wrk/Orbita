//! The read-only view the panel opens outside a release branch (for example on `main`): which
//! releases are published and which workflows are running, refreshed every few seconds.

use std::time::Duration;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};

use crate::model::{self, Outcome};

pub const REFRESH: Duration = Duration::from_secs(15);

pub struct Release {
    pub tag: String,
    pub date: String,
    pub latest: bool,
    pub draft: bool,
    pub pre: bool,
}

pub struct RunInfo {
    pub name: String,
    pub branch: String,
    pub sha: String,
    pub outcome: Outcome,
    pub status: String,
    pub conclusion: String,
}

pub fn parse_releases(json: &str) -> Vec<Release> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else {
        return Vec::new();
    };
    v.as_array()
        .map(|a| {
            a.iter()
                .map(|r| Release {
                    tag: r["tagName"].as_str().unwrap_or("?").to_string(),
                    date: r["publishedAt"]
                        .as_str()
                        .unwrap_or("")
                        .chars()
                        .take(10)
                        .collect(),
                    latest: r["isLatest"].as_bool().unwrap_or(false),
                    draft: r["isDraft"].as_bool().unwrap_or(false),
                    pre: r["isPrerelease"].as_bool().unwrap_or(false),
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn parse_runs(json: &str) -> Vec<RunInfo> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else {
        return Vec::new();
    };
    v.as_array()
        .map(|a| {
            a.iter()
                .map(|r| {
                    let status = r["status"].as_str().unwrap_or("").to_string();
                    let conclusion = r["conclusion"].as_str().unwrap_or("").to_string();
                    RunInfo {
                        name: r["name"].as_str().unwrap_or("?").to_string(),
                        branch: r["headBranch"].as_str().unwrap_or("").to_string(),
                        sha: r["headSha"]
                            .as_str()
                            .unwrap_or("")
                            .chars()
                            .take(7)
                            .collect(),
                        outcome: model::outcome(&status, &conclusion),
                        status,
                        conclusion,
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

pub struct Status {
    /// Why the release panel did not open.
    pub reason: String,
    /// The version in `Cargo.toml`, to say whether it is published.
    pub version: Option<String>,
    pub releases: Vec<Release>,
    pub runs: Vec<RunInfo>,
    pub error: Option<String>,
}

impl Status {
    pub fn published(&self) -> Option<bool> {
        let v = self.version.as_ref()?;
        Some(
            self.releases
                .iter()
                .any(|r| r.tag == format!("v{v}") && !r.draft),
        )
    }

    pub fn running(&self) -> impl Iterator<Item = &RunInfo> {
        self.runs.iter().filter(|r| r.outcome == Outcome::Waiting)
    }

    pub fn draw(&self, f: &mut Frame) {
        let rows = Layout::vertical([
            Constraint::Length(4),
            Constraint::Min(3),
            Constraint::Length(2),
        ])
        .split(f.area());

        let mut head = vec![Line::styled(
            self.reason.clone(),
            Style::default().fg(Color::Yellow),
        )];
        if let Some(v) = &self.version {
            let (mark, color, text) = match self.published() {
                Some(true) => ("✓", Color::Green, "published"),
                _ => ("·", Color::DarkGray, "not published yet"),
            };
            head.push(Line::from(vec![
                Span::raw(format!("Cargo.toml says {v}: ")),
                Span::styled(format!("{mark} {text}"), Style::default().fg(color)),
            ]));
        }
        if let Some(e) = &self.error {
            head.push(Line::styled(
                format!("gh: {e}"),
                Style::default().fg(Color::Red),
            ));
        }
        f.render_widget(Paragraph::new(head), rows[0]);

        let cols = Layout::horizontal([Constraint::Percentage(40), Constraint::Percentage(60)])
            .split(rows[1]);

        let mut rel = vec![Line::styled(
            "Published",
            Style::default().add_modifier(Modifier::BOLD),
        )];
        for r in &self.releases {
            let mut tags = String::new();
            if r.latest {
                tags.push_str("  latest");
            }
            if r.draft {
                tags.push_str("  draft");
            }
            if r.pre {
                tags.push_str("  pre-release");
            }
            rel.push(Line::raw(format!(" {:<10} {}{}", r.tag, r.date, tags)));
        }
        if self.releases.is_empty() {
            rel.push(Line::styled(
                " (none, or gh could not list them)",
                Style::default().fg(Color::DarkGray),
            ));
        }
        f.render_widget(
            Paragraph::new(rel).block(Block::default().borders(Borders::RIGHT)),
            cols[0],
        );

        let mut runs = vec![Line::styled(
            "Workflows",
            Style::default().add_modifier(Modifier::BOLD),
        )];
        let running: Vec<&RunInfo> = self.running().collect();
        if running.is_empty() {
            runs.push(Line::styled(
                " nothing running",
                Style::default().fg(Color::DarkGray),
            ));
        }
        for r in &running {
            runs.push(Line::from(vec![
                Span::styled(" … ", Style::default().fg(Color::Yellow)),
                Span::raw(format!(
                    "{:<22} {:<10} {} ({})",
                    r.name, r.branch, r.sha, r.status
                )),
            ]));
        }
        runs.push(Line::raw(""));
        runs.push(Line::styled(
            "Recently finished",
            Style::default().add_modifier(Modifier::BOLD),
        ));
        for r in self
            .runs
            .iter()
            .filter(|r| r.outcome != Outcome::Waiting)
            .take(8)
        {
            let (m, c) = if r.outcome == Outcome::Success {
                ("✓", Color::Green)
            } else {
                ("✗", Color::Red)
            };
            runs.push(Line::from(vec![
                Span::styled(format!(" {m} "), Style::default().fg(c)),
                Span::raw(format!(
                    "{:<22} {:<10} {} {}",
                    r.name,
                    r.branch,
                    r.sha,
                    if r.outcome == Outcome::Success {
                        ""
                    } else {
                        &r.conclusion
                    }
                )),
            ]));
        }
        f.render_widget(Paragraph::new(runs), cols[1]);

        f.render_widget(
            Paragraph::new(Line::styled(
                "r refresh now · q quit · to publish: git switch -c release-X.Y.Z, scripts/release.sh, run this again",
                Style::default().fg(Color::DarkGray),
            ))
            .block(Block::default().borders(Borders::TOP)),
            rows[2],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    const RELEASES: &str = r#"[{"tagName":"v0.9.19","publishedAt":"2026-12-17T00:38:14Z","isLatest":true,"isDraft":false,"isPrerelease":false},
        {"tagName":"v0.9.17","publishedAt":"2026-12-16T08:08:56Z","isLatest":false,"isDraft":false,"isPrerelease":false}]"#;
    const RUNS: &str = r#"[{"name":"CI","status":"in_progress","conclusion":"","headBranch":"main","headSha":"8edce22d28e0"},
        {"name":"Deploy Orbita Docs","status":"completed","conclusion":"success","headBranch":"main","headSha":"8edce22d28e0"},
        {"name":"CI","status":"completed","conclusion":"failure","headBranch":"main","headSha":"d37696c9c285"}]"#;

    fn screen(s: &Status) -> String {
        let mut t = Terminal::new(TestBackend::new(100, 18)).unwrap();
        t.draw(|f| s.draw(f)).unwrap();
        let b = t.backend().buffer().clone();
        (0..18)
            .map(|y| {
                (0..100)
                    .map(|x| b[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn status(version: &str) -> Status {
        Status {
            reason: "The branch is `main`: there is nothing to publish from here.".into(),
            version: Some(version.into()),
            releases: parse_releases(RELEASES),
            runs: parse_runs(RUNS),
            error: None,
        }
    }

    #[test]
    fn releases_and_runs_are_parsed() {
        let r = parse_releases(RELEASES);
        assert_eq!(
            (r[0].tag.as_str(), r[0].date.as_str(), r[0].latest),
            ("v0.9.19", "2026-12-17", true)
        );
        let runs = parse_runs(RUNS);
        assert_eq!(runs[0].sha, "8edce22");
        assert_eq!(
            runs.iter()
                .filter(|r| r.outcome == Outcome::Waiting)
                .count(),
            1
        );
        assert!(parse_releases("nope").is_empty() && parse_runs("nope").is_empty());
    }

    #[test]
    fn it_says_whether_the_cargo_version_is_published() {
        assert_eq!(status("0.9.19").published(), Some(true));
        assert_eq!(status("0.9.20").published(), Some(false));
    }

    #[test]
    fn the_screen_lists_published_releases_and_what_is_running() {
        let s = screen(&status("0.9.20"));
        for needle in [
            "nothing to publish from here",
            "Cargo.toml says 0.9.20",
            "not published yet",
            "v0.9.19",
            "latest",
            "v0.9.17",
            "Workflows",
            "in_progress",
            "Recently finished",
            "r refresh now",
        ] {
            assert!(s.contains(needle), "{needle}\n{s}");
        }
        assert!(screen(&status("0.9.19")).contains("published"));
    }
}
