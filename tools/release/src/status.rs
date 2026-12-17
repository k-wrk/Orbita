//! The read-only view the panel opens outside a release branch (for example on `main`): which
//! releases are published and which workflows are running, refreshed every few seconds.

use std::time::Duration;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{List, ListItem, ListState, Paragraph, Wrap};

use crate::model::{self, Outcome};
use crate::ui;

pub const REFRESH: Duration = Duration::from_secs(15);

pub struct Release {
    pub tag: String,
    pub date: String,
    pub latest: bool,
    pub draft: bool,
    pub pre: bool,
}

pub struct RunInfo {
    pub id: u64,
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
                        id: r["databaseId"].as_u64().unwrap_or(0),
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

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Focus {
    Releases,
    Runs,
}

/// What `Enter` opened: the lines of a release or of a run, filled in when the fetch ends.
pub struct Detail {
    pub title: String,
    pub lines: Vec<String>,
    pub loading: bool,
}

pub struct Status {
    /// Why the release panel did not open.
    pub reason: String,
    /// The version in `Cargo.toml`, to say whether it is published.
    pub version: Option<String>,
    pub releases: Vec<Release>,
    pub runs: Vec<RunInfo>,
    pub error: Option<String>,
    pub focus: Focus,
    pub rel_state: ListState,
    pub run_state: ListState,
    pub loading: bool,
    pub detail: Option<Detail>,
}

impl Status {
    pub fn new(reason: String, version: Option<String>) -> Self {
        Status {
            reason,
            version,
            releases: Vec::new(),
            runs: Vec::new(),
            error: None,
            focus: Focus::Releases,
            rel_state: ListState::default().with_selected(Some(0)),
            run_state: ListState::default().with_selected(Some(0)),
            loading: true,
            detail: None,
        }
    }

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

    /// Running workflows first, then the finished ones, newest first inside each group.
    pub fn ordered_runs(&self) -> Vec<&RunInfo> {
        let mut v: Vec<&RunInfo> = self.runs.iter().collect();
        v.sort_by_key(|r| r.outcome != Outcome::Waiting);
        v
    }

    pub fn selected_release(&self) -> Option<&Release> {
        self.releases.get(self.rel_state.selected()?)
    }

    pub fn selected_run(&self) -> Option<&RunInfo> {
        self.ordered_runs().get(self.run_state.selected()?).copied()
    }

    pub fn switch_focus(&mut self) {
        self.focus = match self.focus {
            Focus::Releases => Focus::Runs,
            Focus::Runs => Focus::Releases,
        };
    }

    /// Moves the selection of the focused panel by `delta`, staying inside the list.
    pub fn move_selection(&mut self, delta: i32) {
        let (state, len) = match self.focus {
            Focus::Releases => (&mut self.rel_state, self.releases.len()),
            Focus::Runs => (&mut self.run_state, self.runs.len()),
        };
        if len == 0 {
            return;
        }
        let now = state.selected().unwrap_or(0) as i32;
        state.select(Some((now + delta).clamp(0, len as i32 - 1) as usize));
        self.detail = None;
    }

    /// Replaces the data after a refresh, keeping the selections inside the new lists.
    pub fn set_data(&mut self, releases: Vec<Release>, runs: Vec<RunInfo>, error: Option<String>) {
        self.releases = releases;
        self.runs = runs;
        self.error = error;
        self.loading = false;
        for (state, len) in [
            (&mut self.rel_state, self.releases.len()),
            (&mut self.run_state, self.runs.len()),
        ] {
            let sel = state.selected().unwrap_or(0).min(len.saturating_sub(1));
            state.select(if len == 0 { None } else { Some(sel) });
        }
    }

    pub fn draw(&self, f: &mut Frame, tick: u64) {
        let detail_h = if self.detail.is_some() { 9 } else { 0 };
        let rows = Layout::vertical([
            Constraint::Length(3),
            Constraint::Length(3),
            Constraint::Min(4),
            Constraint::Length(detail_h),
            Constraint::Length(1),
        ])
        .split(f.area());
        ui::header(f, rows[0], tick, "status", self.loading);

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
                Span::raw(format!(" Cargo.toml says {v}: ")),
                Span::styled(format!("{mark} {text}"), Style::default().fg(color)),
            ]));
        }
        if let Some(e) = &self.error {
            head.push(Line::styled(
                format!(" gh: {e}"),
                Style::default().fg(Color::Red),
            ));
        }
        f.render_widget(Paragraph::new(head).wrap(Wrap { trim: true }), rows[1]);

        let cols = Layout::horizontal([Constraint::Percentage(40), Constraint::Percentage(60)])
            .split(rows[2]);
        let hi = Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD);

        let items: Vec<ListItem> = self
            .releases
            .iter()
            .map(|r| {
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
                ListItem::new(format!("{:<10} {}{}", r.tag, r.date, tags))
            })
            .collect();
        let focused = self.focus == Focus::Releases;
        let mut rel_state = self.rel_state.clone();
        let list = if items.is_empty() {
            List::new(vec![ListItem::new(if self.loading {
                format!("{} loading…", ui::spin(tick))
            } else {
                "(none, or gh could not list them)".to_string()
            })])
        } else {
            List::new(items)
                .highlight_style(if focused {
                    hi
                } else {
                    Style::default().add_modifier(Modifier::BOLD)
                })
                .highlight_symbol("▸ ")
        };
        f.render_stateful_widget(
            list.block(ui::panel("Published", focused)),
            cols[0],
            &mut rel_state,
        );

        let ordered = self.ordered_runs();
        let items: Vec<ListItem> = ordered
            .iter()
            .map(|r| {
                let (glyph, color) = match r.outcome {
                    Outcome::Waiting => (ui::spin(tick), Color::Yellow),
                    Outcome::Success => ("✓", Color::Green),
                    Outcome::Failure => ("✗", Color::Red),
                };
                let note = match r.outcome {
                    Outcome::Waiting => format!(" ({})", r.status),
                    Outcome::Failure => format!(" {}", r.conclusion),
                    Outcome::Success => String::new(),
                };
                ListItem::new(Line::from(vec![
                    Span::styled(format!("{glyph} "), Style::default().fg(color)),
                    Span::raw(format!("{:<20} {:<9} {}{}", r.name, r.branch, r.sha, note)),
                ]))
            })
            .collect();
        let focused = self.focus == Focus::Runs;
        let mut run_state = self.run_state.clone();
        let list = if items.is_empty() {
            List::new(vec![ListItem::new(if self.loading {
                format!("{} loading…", ui::spin(tick))
            } else {
                "nothing running".to_string()
            })])
        } else {
            List::new(items)
                .highlight_style(if focused { hi } else { Style::default() })
                .highlight_symbol("▸ ")
        };
        let running = self.running().count();
        let title = if running > 0 {
            format!("Workflows · {running} running")
        } else {
            "Workflows".to_string()
        };
        f.render_stateful_widget(
            list.block(ui::panel(title, focused)),
            cols[1],
            &mut run_state,
        );

        if let Some(d) = &self.detail {
            let mut lines: Vec<Line> = Vec::new();
            if d.loading {
                lines.push(Line::styled(
                    format!("{} loading…", ui::spin(tick)),
                    Style::default().fg(Color::Yellow),
                ));
            }
            lines.extend(d.lines.iter().map(|l| Line::raw(l.clone())));
            f.render_widget(
                Paragraph::new(lines)
                    .wrap(Wrap { trim: false })
                    .block(ui::panel(d.title.clone(), true)),
                rows[3],
            );
        }

        f.render_widget(
            Paragraph::new(Line::styled(
                " Tab switch panel · ↑/↓ select · Enter details · Esc close · r refresh · q quit",
                Style::default().fg(Color::DarkGray),
            )),
            rows[4],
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
        let mut t = Terminal::new(TestBackend::new(100, 24)).unwrap();
        t.draw(|f| s.draw(f, 4)).unwrap();
        let b = t.backend().buffer().clone();
        (0..24)
            .map(|y| {
                (0..100)
                    .map(|x| b[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn status(version: &str) -> Status {
        let mut s = Status::new(
            "The branch is `main`: there is nothing to publish from here.".into(),
            Some(version.into()),
        );
        s.set_data(parse_releases(RELEASES), parse_runs(RUNS), None);
        s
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
            "Workflows · 1 running",
            "in_progress",
            "Tab switch panel",
        ] {
            assert!(s.contains(needle), "{needle}\n{s}");
        }
        assert!(screen(&status("0.9.19")).contains("published"));
    }

    #[test]
    fn the_selection_moves_inside_each_panel_and_never_leaves_the_list() {
        let mut s = status("0.9.19");
        assert_eq!(s.selected_release().unwrap().tag, "v0.9.19");
        s.move_selection(1);
        assert_eq!(s.selected_release().unwrap().tag, "v0.9.17");
        s.move_selection(5);
        assert_eq!(
            s.selected_release().unwrap().tag,
            "v0.9.17",
            "stops at the last"
        );
        s.move_selection(-9);
        assert_eq!(
            s.selected_release().unwrap().tag,
            "v0.9.19",
            "stops at the first"
        );
        s.switch_focus();
        assert_eq!(s.focus, Focus::Runs);
        assert!(
            s.selected_run().unwrap().outcome == Outcome::Waiting,
            "running first"
        );
        s.move_selection(1);
        assert_eq!(s.selected_run().unwrap().name, "Deploy Orbita Docs");
    }

    #[test]
    fn a_refresh_keeps_the_selection_inside_a_shorter_list() {
        let mut s = status("0.9.19");
        s.move_selection(1);
        s.set_data(parse_releases(RELEASES), Vec::new(), None);
        assert!(s.selected_run().is_none());
        s.set_data(Vec::new(), Vec::new(), None);
        assert!(s.selected_release().is_none());
        assert!(!s.loading);
    }

    #[test]
    fn details_open_below_the_panels() {
        let mut s = status("0.9.19");
        s.detail = Some(Detail {
            title: "v0.9.19".into(),
            lines: vec!["16 files".into()],
            loading: false,
        });
        let out = screen(&s);
        assert!(out.contains("16 files"), "{out}");
        s.loading = true;
        assert!(screen(&s).contains("status"));
    }
}
