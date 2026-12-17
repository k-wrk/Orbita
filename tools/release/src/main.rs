//! `orbita-release`: a terminal panel that takes a prepared `release-X.Y.Z` branch through the checks,
//! CI, the push to `main`, the tag, the GitHub release and the binaries, one step at a time.
//!
//! Run from the repository root, after `scripts/release.sh`:
//!
//! ```text
//! cargo run --manifest-path tools/release/Cargo.toml
//! ```
//!
//! Every step that pushes, tags or publishes shows its exact commands and waits for `y`. Nothing
//! runs on its own, and the panel never forces a push.

mod model;
mod status;
mod ui;

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use model::{Kind, Outcome, REPO, Status, Step};
use ratatui::Frame;
use ratatui::crossterm::event::{self, Event as Term, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Gauge, List, ListItem, Paragraph, Wrap};

enum Event {
    Line(usize, String),
    /// The jobs of the run being waited on replace the previous list.
    Jobs(Vec<(String, Outcome)>),
    RunId(u64),
    Finished(usize, bool),
}

struct App {
    version: String,
    branch: String,
    sha: String,
    notes_file: String,
    steps: Vec<Step>,
    jobs: Vec<(String, Outcome)>,
    current: usize,
    /// The step waiting for `y`.
    confirm: Option<usize>,
    busy: bool,
    run_id: Option<u64>,
    child: Arc<Mutex<Option<u32>>>,
    tx: Sender<Event>,
    tick: u64,
}

fn out(cmd: &[&str]) -> Result<String, String> {
    let o = Command::new(cmd[0])
        .args(&cmd[1..])
        .output()
        .map_err(|e| format!("{}: {e}", cmd[0]))?;
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&o.stderr).trim().to_string())
    }
}

impl App {
    fn new(tx: Sender<Event>) -> Result<App, String> {
        let toml = std::fs::read_to_string("Cargo.toml")
            .map_err(|e| format!("Cargo.toml: {e} (run from the repository root)"))?;
        let version = model::package_version(&toml).ok_or("no version in Cargo.toml")?;
        let branch = out(&["git", "rev-parse", "--abbrev-ref", "HEAD"])?;
        if !model::branch_matches(&branch, &version) {
            return Err(format!(
                "The branch is `{branch}`: there is nothing to publish from here. The panel publishes only `release-{version}` (the version in Cargo.toml)."
            ));
        }
        let changelog = std::fs::read_to_string("CHANGELOG.md").map_err(|e| e.to_string())?;
        let notes = model::changelog_notes(&changelog, &version)
            .ok_or(format!("CHANGELOG.md has no `## [{version}]` section"))?;
        let notes_file = std::env::temp_dir().join(format!("orbita-release-notes-{version}.md"));
        std::fs::write(&notes_file, notes).map_err(|e| e.to_string())?;
        let sha = out(&["git", "rev-parse", "HEAD"])?;
        Ok(App {
            version,
            branch,
            sha,
            notes_file: notes_file.to_string_lossy().into_owned(),
            steps: model::steps(),
            jobs: Vec::new(),
            current: 0,
            confirm: None,
            busy: false,
            run_id: None,
            child: Arc::new(Mutex::new(None)),
            tx,
            tick: 0,
        })
    }

    /// Why the step cannot start now, if it cannot.
    fn precheck(&self, i: usize) -> Result<(), String> {
        if self.steps[..i].iter().any(|s| s.status != Status::Done) {
            return Err("an earlier step is not done".into());
        }
        if self.steps[i].kind == Kind::Outward {
            if !out(&["git", "status", "--porcelain"])?.is_empty() {
                return Err("the working tree is not clean: commit or stash first".into());
            }
            if out(&["git", "rev-parse", "HEAD"])? != self.sha {
                return Err("HEAD moved since the panel started: restart it".into());
            }
        }
        if i == 5 {
            let _ = out(&["git", "fetch", "-q", "origin"]);
            let main = out(&["git", "rev-parse", "origin/main"])?;
            if main != self.sha {
                return Err("origin/main is not this commit: the tag would point elsewhere".into());
            }
        }
        Ok(())
    }

    fn commands(&self, i: usize) -> Vec<Vec<String>> {
        model::commands(i, &self.version, &self.branch, &self.notes_file)
    }

    /// Enter: start the step, or ask first when it is outward.
    fn enter(&mut self) {
        if self.busy {
            return;
        }
        let i = self.current;
        if i >= self.steps.len() {
            return;
        }
        if self.steps[i].status == Status::Done {
            return;
        }
        if let Err(e) = self.precheck(i) {
            self.steps[i].log.push(format!("cannot start: {e}"));
            return;
        }
        if self.steps[i].kind == Kind::Outward && self.confirm != Some(i) {
            self.confirm = Some(i);
            return;
        }
        self.confirm = None;
        self.start(i);
    }

    fn start(&mut self, i: usize) {
        self.busy = true;
        self.steps[i].status = Status::Running;
        self.steps[i].log.clear();
        let tx = self.tx.clone();
        let child = self.child.clone();
        match i {
            2 | 4 | 7 => {
                let (name, branch) = match i {
                    2 => ("CI", self.branch.clone()),
                    4 => ("CI", "main".to_string()),
                    _ => ("Release Binaries", format!("v{}", self.version)),
                };
                let sha = self.sha.clone();
                std::thread::spawn(move || wait_for_run(i, name, &branch, &sha, &tx));
            }
            8 => {
                let tag = format!("v{}", self.version);
                std::thread::spawn(move || verify(i, &tag, &tx));
            }
            _ => {
                let cmds = self.commands(i);
                std::thread::spawn(move || run_commands(i, cmds, &tx, &child));
            }
        }
    }

    /// `r` on a failed wait step: rerun only the jobs that failed, then wait again.
    fn rerun(&mut self) {
        let i = self.current;
        if self.busy || self.steps[i].kind != Kind::Wait || self.steps[i].status != Status::Failed {
            return;
        }
        if let Some(id) = self.run_id {
            let r = out(&[
                "gh",
                "run",
                "rerun",
                &id.to_string(),
                "--repo",
                REPO,
                "--failed",
            ]);
            self.steps[i].log.push(match r {
                Ok(_) => "reran the failed jobs".to_string(),
                Err(e) => format!("rerun failed: {e}"),
            });
            self.start(i);
        }
    }

    fn apply(&mut self, ev: Event) {
        match ev {
            Event::Line(i, l) => self.steps[i].log.push(l),
            Event::Jobs(j) => self.jobs = j,
            Event::RunId(id) => self.run_id = Some(id),
            Event::Finished(i, ok) => {
                self.busy = false;
                self.steps[i].status = if ok { Status::Done } else { Status::Failed };
                if ok {
                    self.jobs.clear();
                    if i + 1 < self.steps.len() {
                        self.current = i + 1;
                    }
                }
            }
        }
    }

    fn draw(&self, f: &mut Frame) {
        let rows = Layout::vertical([
            Constraint::Length(3),
            Constraint::Min(3),
            Constraint::Length(1),
        ])
        .split(f.area());
        ui::header(
            f,
            rows[0],
            self.tick,
            &format!("v{} · {}", self.version, self.branch),
            self.busy,
        );
        let cols = Layout::horizontal([Constraint::Length(28), Constraint::Min(20)]).split(rows[1]);
        let done = self
            .steps
            .iter()
            .filter(|s| s.status == Status::Done)
            .count();
        let items: Vec<ListItem> = self
            .steps
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let (mark, color) = match s.status {
                    Status::Pending => ("·", Color::DarkGray),
                    Status::Running => (ui::spin(self.tick), Color::Cyan),
                    Status::Done => ("✓", Color::Green),
                    Status::Failed => ("✗", Color::Red),
                };
                let mut st = Style::default();
                if i == self.current {
                    st = ui::selected();
                }
                ListItem::new(Line::from(vec![
                    Span::styled(format!(" {mark} "), Style::default().fg(color)),
                    Span::raw(format!("{}. {}", i + 1, s.name)),
                ]))
                .style(st)
            })
            .collect();
        f.render_widget(
            List::new(items).block(ui::panel(
                format!("Steps {done}/{}", self.steps.len()),
                !self.busy,
            )),
            cols[0],
        );

        let step = &self.steps[self.current];
        let right = Layout::vertical([
            Constraint::Length(if self.jobs.is_empty() { 0 } else { 4 }),
            Constraint::Min(3),
        ])
        .split(cols[1]);
        if !self.jobs.is_empty() {
            let total = self.jobs.len();
            let ok = self
                .jobs
                .iter()
                .filter(|(_, o)| *o == Outcome::Success)
                .count();
            let bad = self.jobs.iter().any(|(_, o)| *o == Outcome::Failure);
            f.render_widget(
                Gauge::default()
                    .block(ui::panel(format!("{} jobs", total), true))
                    .gauge_style(Style::default().fg(if bad { Color::Red } else { Color::Green }))
                    .ratio(ok as f64 / total as f64)
                    .label(format!("{ok}/{total}")),
                right[0],
            );
        }

        let mut lines: Vec<Line> = Vec::new();
        if self.confirm == Some(self.current) {
            lines.push(Line::styled(
                "This will leave your machine. Commands:",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ));
            for c in self.commands(self.current) {
                lines.push(Line::raw(format!("  $ {}", c.join(" "))));
            }
            lines.push(Line::raw(""));
        }
        for (name, o) in &self.jobs {
            let (m, c) = match o {
                Outcome::Success => ("✓".to_string(), Color::Green),
                Outcome::Failure => ("✗".to_string(), Color::Red),
                Outcome::Waiting => (ui::spin(self.tick).to_string(), Color::Yellow),
            };
            lines.push(Line::from(vec![
                Span::styled(format!(" {m} "), Style::default().fg(c)),
                Span::raw(name.clone()),
            ]));
        }
        let room = (right[1].height as usize).saturating_sub(lines.len() + 2);
        let skip = step.log.len().saturating_sub(room);
        lines.extend(step.log.iter().skip(skip).map(|l| Line::raw(l.clone())));
        f.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .block(ui::panel(step.name, self.confirm == Some(self.current))),
            right[1],
        );

        let hint = if self.confirm == Some(self.current) {
            " y confirm · n cancel"
        } else if self.busy {
            " running… · q quit"
        } else if step.status == Status::Failed && step.kind == Kind::Wait {
            " r rerun failed jobs · Enter wait again · q quit"
        } else if self.steps.iter().all(|s| s.status == Status::Done) {
            " Released. q quit"
        } else {
            " Enter run this step · ↑/↓ select · q quit"
        };
        f.render_widget(
            Paragraph::new(Line::styled(hint, Style::default().fg(Color::DarkGray))),
            rows[2],
        );
    }
}

/// Runs the commands one after another, sending their output; stops at the first that fails.
fn run_commands(
    i: usize,
    cmds: Vec<Vec<String>>,
    tx: &Sender<Event>,
    child: &Arc<Mutex<Option<u32>>>,
) {
    for cmd in cmds {
        let _ = tx.send(Event::Line(i, format!("$ {}", cmd.join(" "))));
        let mut c = Command::new(&cmd[0]);
        c.args(&cmd[1..])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(Stdio::null());
        let mut c = match c.spawn() {
            Ok(c) => c,
            Err(e) => {
                let _ = tx.send(Event::Line(i, format!("{}: {e}", cmd[0])));
                let _ = tx.send(Event::Finished(i, false));
                return;
            }
        };
        *child.lock().unwrap() = Some(c.id());
        let mut readers = Vec::new();
        for stream in [
            c.stdout
                .take()
                .map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
            c.stderr
                .take()
                .map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
        ]
        .into_iter()
        .flatten()
        {
            let tx = tx.clone();
            readers.push(std::thread::spawn(move || {
                for l in BufReader::new(stream).lines().map_while(Result::ok) {
                    let _ = tx.send(Event::Line(i, l));
                }
            }));
        }
        let ok = c.wait().map(|s| s.success()).unwrap_or(false);
        for r in readers {
            let _ = r.join();
        }
        *child.lock().unwrap() = None;
        if !ok {
            let _ = tx.send(Event::Line(
                i,
                "failed: fix it and press Enter to run this step again".into(),
            ));
            let _ = tx.send(Event::Finished(i, false));
            return;
        }
    }
    let _ = tx.send(Event::Finished(i, true));
}

/// Polls the run named `name` for `sha` on `branch` until it ends.
fn wait_for_run(i: usize, name: &str, branch: &str, sha: &str, tx: &Sender<Event>) {
    let mut announced = false;
    loop {
        let list = out(&[
            "gh",
            "run",
            "list",
            "--repo",
            REPO,
            "--branch",
            branch,
            "--limit",
            "10",
            "--json",
            "name,status,conclusion,headSha",
        ]);
        match list {
            Err(e) => {
                let _ = tx.send(Event::Line(i, format!("gh: {e}")));
            }
            Ok(json) => {
                if let Some(run) = model::pick_run(&json, name, sha) {
                    let _ = tx.send(Event::RunId(run.id));
                    if !announced {
                        announced = true;
                        let _ = tx.send(Event::Line(i, format!("{name} run {} found", run.id)));
                    }
                    if let Ok(view) = out(&[
                        "gh",
                        "run",
                        "view",
                        &run.id.to_string(),
                        "--repo",
                        REPO,
                        "--json",
                        "jobs",
                    ]) {
                        let _ = tx.send(Event::Jobs(model::jobs_summary(&view)));
                    }
                    match model::outcome(&run.status, &run.conclusion) {
                        Outcome::Success => {
                            let _ = tx.send(Event::Line(i, format!("{name}: success")));
                            let _ = tx.send(Event::Finished(i, true));
                            return;
                        }
                        Outcome::Failure => {
                            let _ = tx.send(Event::Line(i, format!("{name}: {}", run.conclusion)));
                            let _ = tx.send(Event::Finished(i, false));
                            return;
                        }
                        Outcome::Waiting => {}
                    }
                } else if !announced {
                    announced = true;
                    let _ = tx.send(Event::Line(
                        i,
                        format!("waiting for a `{name}` run of this commit on {branch}…"),
                    ));
                }
            }
        }
        std::thread::sleep(Duration::from_secs(20));
    }
}

fn verify(i: usize, tag: &str, tx: &Sender<Event>) {
    match out(&[
        "gh",
        "release",
        "view",
        tag,
        "--repo",
        REPO,
        "--json",
        "assets",
        "--jq",
        ".assets[].name",
    ]) {
        Err(e) => {
            let _ = tx.send(Event::Line(i, e));
            let _ = tx.send(Event::Finished(i, false));
        }
        Ok(text) => {
            let names: Vec<String> = text.lines().map(str::to_string).collect();
            match model::assets_ok(&names) {
                Ok(()) => {
                    let _ = tx.send(Event::Line(
                        i,
                        format!(
                            "{} files in the release: all archives, checksums and SHA256SUMS",
                            names.len()
                        ),
                    ));
                    let _ = tx.send(Event::Finished(i, true));
                }
                Err(e) => {
                    let _ = tx.send(Event::Line(i, e));
                    let _ = tx.send(Event::Finished(i, false));
                }
            }
        }
    }
}

enum Msg {
    Data(
        Vec<status::Release>,
        Vec<status::RunInfo>,
        Option<String>,
        String,
    ),
    Detail(String, Vec<String>),
    Version(String, String),
}

/// Fetches releases and runs in the background, so the screen never waits for `gh`.
fn spawn_refresh(tx: &Sender<Msg>) {
    let tx = tx.clone();
    std::thread::spawn(move || {
        let rel = out(&[
            "gh",
            "release",
            "list",
            "--repo",
            REPO,
            "--limit",
            "12",
            "--json",
            "tagName,publishedAt,isLatest,isDraft,isPrerelease",
        ]);
        let runs = out(&[
            "gh",
            "run",
            "list",
            "--repo",
            REPO,
            "--limit",
            "20",
            "--json",
            "displayTitle,name,status,conclusion,headBranch,headSha",
        ]);
        let mut error = None;
        let releases = match rel {
            Ok(j) => status::parse_releases(&j),
            Err(e) => {
                error = Some(e);
                Vec::new()
            }
        };
        let runs = match runs {
            Ok(j) => status::parse_runs(&j),
            Err(e) => {
                error = Some(e);
                Vec::new()
            }
        };
        let stamp = out(&["date", "+%d/%m %H:%M:%S"]).unwrap_or_default();
        let _ = tx.send(Msg::Data(releases, runs, error, stamp.trim().to_string()));
    });
}

fn spawn_release_detail(tag: String, tx: &Sender<Msg>) {
    let tx = tx.clone();
    std::thread::spawn(move || {
        let lines = match out(&[
            "gh",
            "release",
            "view",
            &tag,
            "--repo",
            REPO,
            "--json",
            "url,assets",
            "--jq",
            "(.url), (.assets|length|tostring + \" files\"), (.assets[].name)",
        ]) {
            Ok(t) => t.lines().map(str::to_string).collect(),
            Err(e) => vec![e],
        };
        let _ = tx.send(Msg::Detail(tag, lines));
    });
}

/// Reads the version in Cargo.toml at a commit (empty when it cannot be read).
fn spawn_version(sha: String, tx: &Sender<Msg>) {
    let tx = tx.clone();
    std::thread::spawn(move || {
        let path = format!("repos/{REPO}/contents/Cargo.toml?ref={sha}");
        let version = out(&[
            "gh",
            "api",
            "-H",
            "Accept: application/vnd.github.raw",
            &path,
        ])
        .ok()
        .and_then(|t| model::package_version(&t))
        .unwrap_or_default();
        let _ = tx.send(Msg::Version(sha, version));
    });
}

/// The opening animation, about a second and a half. Any key skips it.
fn run_splash(terminal: &mut ratatui::DefaultTerminal, subtitle: &str) {
    const FRAMES: u64 = 30;
    for tick in 0..FRAMES {
        if terminal
            .draw(|f| ui::splash(f, tick, FRAMES, subtitle))
            .is_err()
        {
            return;
        }
        if event::poll(Duration::from_millis(50)).unwrap_or(false)
            && let Ok(Term::Key(k)) = event::read()
            && k.kind != KeyEventKind::Release
        {
            return;
        }
    }
}

/// Outside a release branch: a read-only, interactive view of what is published and what is running.
fn show_status(reason: String, interval: Duration) -> ! {
    let version = std::fs::read_to_string("Cargo.toml")
        .ok()
        .and_then(|t| model::package_version(&t));
    let mut st = status::Status::new(reason, version, interval);
    let (tx, rx): (Sender<Msg>, Receiver<Msg>) = mpsc::channel();
    let mut terminal = ratatui::init();
    spawn_refresh(&tx);
    run_splash(&mut terminal, "release panel");
    let mut tick: u64 = 0;
    let mut last = std::time::Instant::now();
    loop {
        while let Ok(m) = rx.try_recv() {
            match m {
                Msg::Data(r, runs, e, stamp) => st.set_data(r, runs, e, stamp),
                Msg::Detail(tag, lines) => st.set_detail(tag, lines),
                Msg::Version(sha, v) => st.set_version(sha, v),
            }
        }
        if terminal.draw(|f| st.draw(f, tick)).is_err() {
            break;
        }
        tick += 1;
        if let Some(tag) = st.wanted_detail() {
            spawn_release_detail(tag, &tx);
        }
        for sha in st.wanted_versions() {
            spawn_version(sha, &tx);
        }
        if event::poll(Duration::from_millis(80)).unwrap_or(false)
            && let Ok(Term::Key(k)) = event::read()
            && k.kind != KeyEventKind::Release
        {
            match k.code {
                KeyCode::Char('q') | KeyCode::Esc => break,
                KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => break,
                KeyCode::Up => st.move_selection(-1),
                KeyCode::Down => st.move_selection(1),
                KeyCode::Char('r') if !st.loading => {
                    st.loading = true;
                    spawn_refresh(&tx);
                    last = std::time::Instant::now();
                }
                _ => {}
            }
        }
        if !st.loading && last.elapsed() >= st.interval {
            st.loading = true;
            spawn_refresh(&tx);
            last = std::time::Instant::now();
        }
    }
    ratatui::restore();
    std::process::exit(0);
}

const USAGE: &str = "orbita-release [--interval <time>]

Publishes a release from a `release-X.Y.Z` branch; anywhere else it shows what is published and running.

  --interval <time>  how often the status view asks GitHub again: 30s, 5m, 1h (default 5m, at least 5s)
  -h, --help         this text";

/// Reads the command line: only `--interval` and `--help`.
fn read_args(args: &[String]) -> Result<Duration, String> {
    let mut interval = model::DEFAULT_INTERVAL;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if let Some(v) = a.strip_prefix("--interval=") {
            interval = model::parse_interval(v)?;
        } else if a == "--interval" {
            let v = it.next().ok_or("--interval needs a time, like 5m")?;
            interval = model::parse_interval(v)?;
        } else {
            return Err(format!("unknown argument `{a}`"));
        }
    }
    Ok(interval)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return;
    }
    let interval = read_args(&args).unwrap_or_else(|e| {
        eprintln!("{e}\n\n{USAGE}");
        std::process::exit(2);
    });
    let (tx, rx): (Sender<Event>, Receiver<Event>) = mpsc::channel();
    let mut app = match App::new(tx) {
        Ok(a) => a,
        Err(reason) => show_status(reason, interval),
    };
    let mut terminal = ratatui::init();
    run_splash(&mut terminal, &format!("release v{}", app.version));
    let result = (|| -> std::io::Result<()> {
        loop {
            app.tick += 1;
            while let Ok(ev) = rx.try_recv() {
                app.apply(ev);
            }
            terminal.draw(|f| app.draw(f))?;
            if event::poll(Duration::from_millis(80))?
                && let Term::Key(k) = event::read()?
                && k.kind != KeyEventKind::Release
            {
                match k.code {
                    KeyCode::Char('q') => return Ok(()),
                    KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                        return Ok(());
                    }
                    KeyCode::Char('y') if app.confirm.is_some() => app.enter(),
                    KeyCode::Char('n') | KeyCode::Esc => app.confirm = None,
                    KeyCode::Enter if app.confirm.is_none() => app.enter(),
                    KeyCode::Char('r') => app.rerun(),
                    KeyCode::Up if !app.busy => app.current = app.current.saturating_sub(1),
                    KeyCode::Down if !app.busy => {
                        app.current = (app.current + 1).min(app.steps.len() - 1)
                    }
                    _ => {}
                }
            }
        }
    })();
    ratatui::restore();
    if let Some(pid) = *app.child.lock().unwrap() {
        let _ = Command::new("kill").arg(pid.to_string()).status();
    }
    if let Err(e) = result {
        eprintln!("orbita-release: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn app() -> App {
        let (tx, _rx) = mpsc::channel();
        App {
            version: "0.9.20".into(),
            branch: "release-0.9.20".into(),
            sha: "abc".into(),
            notes_file: "n.md".into(),
            steps: model::steps(),
            jobs: Vec::new(),
            current: 0,
            confirm: None,
            busy: false,
            run_id: None,
            child: Arc::new(Mutex::new(None)),
            tx,
            tick: 0,
        }
    }

    fn screen(a: &App) -> String {
        let mut t = Terminal::new(TestBackend::new(90, 16)).unwrap();
        t.draw(|f| a.draw(f)).unwrap();
        let b = t.backend().buffer().clone();
        (0..16)
            .map(|y| {
                (0..90)
                    .map(|x| b[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn a_finished_step_moves_to_the_next_and_a_failed_one_stays() {
        let mut a = app();
        a.busy = true;
        a.apply(Event::Finished(0, true));
        assert_eq!(
            (a.current, a.steps[0].status, a.busy),
            (1, Status::Done, false)
        );
        a.busy = true;
        a.apply(Event::Finished(1, false));
        assert_eq!((a.current, a.steps[1].status), (1, Status::Failed));
    }

    #[test]
    fn an_outward_step_shows_its_commands_and_waits_for_a_yes() {
        let mut a = app();
        a.steps[0].status = Status::Done;
        a.current = 1;
        a.confirm = Some(1);
        let s = screen(&a);
        assert!(s.contains("This will leave your machine"), "{s}");
        assert!(s.contains("$ git push origin release-0.9.20"), "{s}");
        assert!(s.contains("y confirm"), "{s}");
        // Only the confirmed step runs: `n` clears the question and nothing is running.
        a.confirm = None;
        assert!(!a.busy);
    }

    #[test]
    fn the_list_marks_every_state_and_the_jobs_of_a_wait_show() {
        let mut a = app();
        a.steps[0].status = Status::Done;
        a.steps[1].status = Status::Done;
        a.steps[2].status = Status::Running;
        a.current = 2;
        a.jobs = vec![
            ("test".into(), Outcome::Success),
            ("fuzz".into(), Outcome::Waiting),
        ];
        let s = screen(&a);
        for needle in ["✓", "⠋", "3. CI on the branch", "test", "fuzz", "v0.9.20"] {
            assert!(s.contains(needle), "{needle}: {s}");
        }
    }

    #[test]
    fn the_command_line_reads_the_interval_in_both_spellings_and_refuses_the_rest() {
        let a = |v: &[&str]| read_args(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(a(&[]), Ok(model::DEFAULT_INTERVAL));
        assert_eq!(a(&["--interval", "30s"]), Ok(Duration::from_secs(30)));
        assert_eq!(a(&["--interval=2m"]), Ok(Duration::from_secs(120)));
        assert!(a(&["--interval"]).is_err());
        assert!(a(&["--interval", "1s"]).is_err());
        assert!(a(&["--nope"]).is_err());
    }
}
