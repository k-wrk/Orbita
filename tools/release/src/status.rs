//! The read-only view the panel opens outside a release branch (for example on `main`): which
//! releases are published and which workflows are running, refreshed every few seconds.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{List, ListItem, ListState, Paragraph, Wrap};

use crate::model::{self, Outcome};
use crate::ui;

pub struct Release {
    pub tag: String,
    pub date: String,
    pub latest: bool,
    pub draft: bool,
    pub pre: bool,
}

pub struct RunInfo {
    /// The commit subject (or the release name for a tag run).
    pub title: String,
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
                        title: r["displayTitle"].as_str().unwrap_or("").to_string(),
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

/// What the selected row of the left column stands for.
pub enum Selected<'a> {
    /// The first row: what is running now.
    Running,
    Release(&'a Release),
}

pub struct Status {
    /// Why the release panel did not open.
    pub reason: String,
    /// The version in `Cargo.toml`, to say whether it is published.
    pub version: Option<String>,
    pub releases: Vec<Release>,
    pub runs: Vec<RunInfo>,
    pub error: Option<String>,
    /// Row 0 is "running now"; rows 1.. are the releases.
    pub state: ListState,
    pub loading: bool,
    /// Lines of each release already fetched (url, file count, file names), by tag.
    details: HashMap<String, Vec<String>>,
    requested: HashSet<String>,
    /// Version in Cargo.toml at each commit (short sha), fetched once.
    versions: HashMap<String, String>,
    versions_requested: HashSet<String>,
    /// Date and time of the last check.
    updated: Option<String>,
    /// How often the data is fetched again.
    pub interval: Duration,
}

impl Status {
    pub fn new(reason: String, version: Option<String>, interval: Duration) -> Self {
        Status {
            reason,
            version,
            releases: Vec::new(),
            runs: Vec::new(),
            error: None,
            state: ListState::default().with_selected(Some(0)),
            loading: true,
            details: HashMap::new(),
            requested: HashSet::new(),
            versions: HashMap::new(),
            versions_requested: HashSet::new(),
            updated: None,
            interval,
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

    pub fn selected(&self) -> Selected<'_> {
        match self.state.selected().unwrap_or(0) {
            0 => Selected::Running,
            n => self
                .releases
                .get(n - 1)
                .map_or(Selected::Running, Selected::Release),
        }
    }

    /// Moves the selection by `delta`, staying inside the list.
    pub fn move_selection(&mut self, delta: i32) {
        let last = self.releases.len() as i32;
        let now = self.state.selected().unwrap_or(0) as i32;
        self.state
            .select(Some((now + delta).clamp(0, last) as usize));
    }

    /// Replaces the data after a refresh, keeping the selection inside the new list.
    pub fn set_data(
        &mut self,
        releases: Vec<Release>,
        runs: Vec<RunInfo>,
        error: Option<String>,
        stamp: String,
    ) {
        self.releases = releases;
        self.runs = runs;
        self.error = error;
        self.loading = false;
        self.updated = Some(stamp);
        let sel = self.state.selected().unwrap_or(0).min(self.releases.len());
        self.state.select(Some(sel));
    }

    /// The tag whose files still have to be fetched: the selected release, once.
    pub fn wanted_detail(&mut self) -> Option<String> {
        let Selected::Release(r) = self.selected() else {
            return None;
        };
        let tag = r.tag.clone();
        if self.details.contains_key(&tag) || !self.requested.insert(tag.clone()) {
            return None;
        }
        Some(tag)
    }

    /// Commits of the listed runs whose Cargo.toml version is not known yet (each is asked once).
    pub fn wanted_versions(&mut self) -> Vec<String> {
        let mut out = Vec::new();
        for r in &self.runs {
            if !r.branch.starts_with('v')
                && !r.sha.is_empty()
                && self.versions_requested.insert(r.sha.clone())
            {
                out.push(r.sha.clone());
            }
        }
        out
    }

    pub fn set_version(&mut self, sha: String, version: String) {
        self.versions.insert(sha, version);
    }

    /// The version a run is about: the tag for a release run, else Cargo.toml at its commit.
    fn run_version(&self, r: &RunInfo) -> String {
        if r.branch.starts_with('v') {
            return r.branch.clone();
        }
        match self.versions.get(&r.sha) {
            Some(v) if v.is_empty() => String::new(),
            Some(v) => format!("Cargo.toml {v}"),
            None => "Cargo.toml …".to_string(),
        }
    }

    pub fn set_detail(&mut self, tag: String, lines: Vec<String>) {
        self.details.insert(tag, lines);
    }

    /// The first row of the left column, one line: what is running now. `on` paints the selection band.
    fn running_row(&self, tick: u64, on: bool) -> Line<'static> {
        let n = self.running().count();
        let (text, style) = if n == 0 {
            (
                "· nothing running".to_string(),
                Style::default().fg(Color::DarkGray),
            )
        } else {
            (
                format!("{} {n} running now", ui::spin(tick)),
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            )
        };
        let mark = if on { "▸ " } else { "  " };
        let line = Line::from(vec![Span::raw(mark), Span::styled(text, style)]);
        if on { line.style(ui::selected()) } else { line }
    }

    fn run_line(r: &RunInfo, tick: u64) -> Line<'static> {
        let (glyph, color) = match r.outcome {
            Outcome::Waiting => (ui::spin(tick), Color::Yellow),
            Outcome::Success => ("✓", Color::Green),
            Outcome::Failure => ("✗", Color::Red),
        };
        let note = match r.outcome {
            Outcome::Waiting => format!(" {}", r.status),
            Outcome::Failure => format!(" {}", r.conclusion),
            Outcome::Success => String::new(),
        };
        Line::from(vec![
            Span::styled(format!("{glyph} "), Style::default().fg(color)),
            Span::raw(format!("{:<20} {:<9} {}{}", r.name, r.branch, r.sha, note)),
        ])
    }

    /// The run, and under it its version and the commit subject, so it is clear what each one is about.
    fn run_lines(&self, r: &RunInfo, tick: u64, width: usize) -> Vec<Line<'static>> {
        let mut v = vec![Self::run_line(r, tick)];
        let version = self.run_version(r);
        let mut sub = String::from("  ");
        if !version.is_empty() {
            sub.push_str(&version);
            sub.push_str(" · ");
        }
        sub.push_str(&r.title);
        if sub.chars().count() > width {
            sub = sub
                .chars()
                .take(width.saturating_sub(1))
                .collect::<String>()
                + "…";
        }
        v.push(Line::styled(sub, Style::default().fg(Color::Gray)));
        v.push(Line::raw(""));
        v
    }

    /// The right panel: a title and the lines of whatever the left column has selected.
    fn detail(&self, tick: u64, width: usize) -> (String, Vec<Line<'static>>) {
        let dim = Style::default().fg(Color::DarkGray);
        match self.selected() {
            Selected::Running => {
                let mut lines = Vec::new();
                let latest = self
                    .releases
                    .iter()
                    .find(|r| r.latest)
                    .map_or("none", |r| r.tag.as_str());
                lines.push(Line::from(vec![
                    Span::styled("Latest published: ", dim),
                    Span::styled(
                        latest.to_string(),
                        Style::default()
                            .fg(Color::Green)
                            .add_modifier(Modifier::BOLD),
                    ),
                ]));
                lines.push(Line::styled(
                    "These runs check newer commits on main; they are not published releases.",
                    dim,
                ));
                lines.push(Line::raw(""));
                let running: Vec<&RunInfo> = self.running().collect();
                if running.is_empty() {
                    lines.push(Line::styled("Nothing is running.", dim));
                }
                for r in &running {
                    lines.extend(self.run_lines(r, tick, width));
                }
                let done: Vec<&RunInfo> = self
                    .runs
                    .iter()
                    .filter(|r| r.outcome != Outcome::Waiting)
                    .take(10)
                    .collect();
                if !done.is_empty() {
                    lines.push(Line::raw(""));
                    lines.push(Line::styled("Recently finished", dim));
                    for r in &done {
                        lines.extend(self.run_lines(r, tick, width));
                    }
                }
                (format!("Running now · {}", running.len()), lines)
            }
            Selected::Release(r) => {
                let mut lines = vec![Line::from(vec![
                    Span::styled("published ", dim),
                    Span::raw(r.date.clone()),
                ])];
                let flags: Vec<&str> = [
                    (r.latest, "latest"),
                    (r.draft, "draft"),
                    (r.pre, "pre-release"),
                ]
                .iter()
                .filter(|(on, _)| *on)
                .map(|(_, n)| *n)
                .collect();
                if !flags.is_empty() {
                    lines.push(Line::styled(
                        flags.join(" · "),
                        Style::default().fg(ui::ACCENT),
                    ));
                }
                lines.push(Line::raw(""));
                match self.details.get(&r.tag) {
                    None => lines.push(Line::styled(
                        format!("{} loading files…", ui::spin(tick)),
                        Style::default().fg(Color::Yellow),
                    )),
                    Some(d) => {
                        for (i, l) in d.iter().enumerate() {
                            let st = match i {
                                0 => Style::default().fg(Color::Blue),
                                1 => dim,
                                _ => Style::default(),
                            };
                            lines.push(Line::styled(l.clone(), st));
                        }
                    }
                }
                (r.tag.clone(), lines)
            }
        }
    }

    pub fn draw(&self, f: &mut Frame, tick: u64) {
        let rows = Layout::vertical([
            Constraint::Length(3),
            Constraint::Length(1),
            Constraint::Length(3),
            Constraint::Length(1),
            Constraint::Min(4),
            Constraint::Length(1),
        ])
        .split(f.area());
        let every = model::show_interval(self.interval);
        let right = match &self.updated {
            None => format!("{} · loading", model::REPO),
            Some(t) => format!("{} · last checked {t} · every {every}", model::REPO),
        };
        ui::header(f, rows[0], tick, &right, self.loading);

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
        f.render_widget(
            Paragraph::new(head).wrap(Wrap { trim: true }),
            rows[2].inner(ratatui::layout::Margin::new(2, 0)),
        );

        let cols = Layout::horizontal([Constraint::Percentage(44), Constraint::Percentage(56)])
            .spacing(1)
            .split(rows[4]);

        let block = ui::panel("Published", true);
        let inner = block.inner(cols[0]);
        f.render_widget(block, cols[0]);
        // The running row is a line of its own, then a blank line, then the releases: so the selection
        // band never paints the blank line.
        let parts = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(1),
        ])
        .split(inner);
        let sel = self.state.selected().unwrap_or(0);
        f.render_widget(Paragraph::new(self.running_row(tick, sel == 0)), parts[0]);

        let mut items: Vec<ListItem> = Vec::new();
        if self.releases.is_empty() {
            items.push(ListItem::new(if self.loading {
                format!("{} loading…", ui::spin(tick))
            } else {
                "(no releases, or gh could not list them)".to_string()
            }));
        }
        items.extend(self.releases.iter().map(|r| {
            let mark = if r.latest { "  ● latest" } else { "" };
            ListItem::new(format!("{:<10} {}{}", r.tag, r.date, mark))
        }));
        let list = List::new(items)
            .highlight_style(ui::selected())
            .highlight_symbol("▸ ");
        let mut state =
            ListState::default().with_selected(if sel == 0 || self.releases.is_empty() {
                None
            } else {
                Some(sel - 1)
            });
        f.render_stateful_widget(list, parts[2], &mut state);

        let (title, lines) = self.detail(tick, cols[1].width.saturating_sub(6) as usize);
        f.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .block(ui::panel(title, false)),
            cols[1],
        );

        f.render_widget(
            Paragraph::new(Line::styled(
                " ↑/↓ select · r refresh · q quit",
                Style::default().fg(Color::DarkGray),
            )),
            rows[5],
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
    const RUNS: &str = r#"[{"name":"CI","displayTitle":"feat(release): the panel","status":"in_progress","conclusion":"","headBranch":"main","headSha":"8edce22d28e0"},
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
            model::DEFAULT_INTERVAL,
        );
        s.set_data(
            parse_releases(RELEASES),
            parse_runs(RUNS),
            None,
            "17/12 14:30:00".into(),
        );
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
    fn the_left_column_lists_releases_with_a_running_row_and_the_right_shows_the_selection() {
        let mut s = status("0.9.20");
        let out = screen(&s);
        for needle in [
            "nothing to publish from here",
            "Cargo.toml says 0.9.20",
            "not published yet",
            "1 running now",
            "v0.9.19",
            "latest",
            "v0.9.17",
            "Running now · 1",
            "in_progress",
            "Latest published: v0.9.19",
            "newer commits on main",
            "Cargo.toml …",
            "Recently finished",
            "feat(release): the panel",
            "select",
        ] {
            assert!(out.contains(needle), "{needle}\n{out}");
        }
        s.move_selection(1);
        let out = screen(&s);
        assert!(
            out.contains("published 2026-12-17") && out.contains("loading files"),
            "{out}"
        );
        s.set_detail(
            "v0.9.19".into(),
            vec![
                "https://example.test/v0.9.19".into(),
                "15 files".into(),
                "ob-linux.tar.gz".into(),
            ],
        );
        let out = screen(&s);
        assert!(
            out.contains("15 files")
                && out.contains("ob-linux.tar.gz")
                && !out.contains("loading files"),
            "{out}"
        );
        assert!(screen(&status("0.9.19")).contains("published"));
    }

    #[test]
    fn nothing_running_is_said_in_both_columns() {
        let mut s = status("0.9.19");
        s.set_data(parse_releases(RELEASES), Vec::new(), None, "x".into());
        let out = screen(&s);
        assert!(
            out.contains("nothing running") && out.contains("Nothing is running"),
            "{out}"
        );
    }

    #[test]
    fn the_selection_stays_inside_the_list() {
        let mut s = status("0.9.19");
        assert!(matches!(s.selected(), Selected::Running));
        s.move_selection(-3);
        assert!(matches!(s.selected(), Selected::Running));
        s.move_selection(1);
        assert!(matches!(s.selected(), Selected::Release(r) if r.tag == "v0.9.19"));
        s.move_selection(9);
        assert!(matches!(s.selected(), Selected::Release(r) if r.tag == "v0.9.17"));
    }

    #[test]
    fn a_release_is_fetched_once_and_only_when_selected() {
        let mut s = status("0.9.19");
        assert_eq!(s.wanted_detail(), None, "the running row has no files");
        s.move_selection(1);
        assert_eq!(s.wanted_detail().as_deref(), Some("v0.9.19"));
        assert_eq!(s.wanted_detail(), None, "already requested");
        s.set_detail("v0.9.19".into(), vec![]);
        s.move_selection(1);
        s.move_selection(-1);
        assert_eq!(s.wanted_detail(), None, "cached");
    }

    #[test]
    fn a_refresh_keeps_the_selection_inside_a_shorter_list() {
        let mut s = status("0.9.19");
        s.move_selection(2);
        s.set_data(Vec::new(), Vec::new(), None, "x".into());
        assert!(matches!(s.selected(), Selected::Running));
        assert!(!s.loading);
    }

    #[test]
    fn each_run_shows_the_cargo_version_of_its_commit_fetched_once() {
        let mut s = status("0.9.19");
        let wanted = s.wanted_versions();
        assert!(wanted.contains(&"8edce22".to_string()) && wanted.contains(&"d37696c".to_string()));
        assert!(s.wanted_versions().is_empty(), "asked once");
        s.set_version("8edce22".into(), "0.9.19".into());
        let out = screen(&s);
        assert!(
            out.contains("Cargo.toml 0.9.19 · feat(release): the panel"),
            "{out}"
        );
    }

    #[test]
    fn a_long_commit_subject_is_cut_with_an_ellipsis_instead_of_wrapping() {
        let mut s = status("0.9.19");
        s.runs[0].title = "feat: ".to_string() + &"very long ".repeat(20);
        let out = screen(&s);
        assert!(
            out.contains("…")
                && !out.contains(
                    "very long very long very long very long very long very long very long"
                ),
            "{out}"
        );
    }

    #[test]
    fn the_header_shows_the_date_and_time_of_the_last_check_and_the_interval() {
        let out = screen(&status("0.9.19"));
        assert!(
            out.contains("last checked 17/12 14:30:00 · every 5m"),
            "{out}"
        );
        let loading = Status::new("x".into(), None, Duration::from_secs(60));
        let mut t = Terminal::new(TestBackend::new(100, 24)).unwrap();
        t.draw(|f| loading.draw(f, 0)).unwrap();
        let b = t.backend().buffer().clone();
        let top: String = (0..100).map(|x| b[(x, 1)].symbol().to_string()).collect();
        assert!(top.contains("loading"), "{top}");
    }

    #[test]
    fn the_selection_band_covers_only_the_selected_row_not_the_blank_line_under_it() {
        let s = status("0.9.19");
        let mut t = Terminal::new(TestBackend::new(100, 24)).unwrap();
        t.draw(|f| s.draw(f, 0)).unwrap();
        let b = t.backend().buffer().clone();
        let row = (0..24)
            .find(|&y| {
                (0..100)
                    .map(|x| b[(x, y)].symbol().to_string())
                    .collect::<String>()
                    .contains("running now")
            })
            .expect("the running row");
        let bg = |y: u16| b[(10, y)].bg;
        assert_eq!(
            bg(row),
            ui::selected().bg.unwrap(),
            "the selected row has the band"
        );
        assert_ne!(
            bg(row + 1),
            ui::selected().bg.unwrap(),
            "the blank line under it has none"
        );
        assert_ne!(
            bg(row + 2),
            ui::selected().bg.unwrap(),
            "nor the releases below"
        );
    }
}
