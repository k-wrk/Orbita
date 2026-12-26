//! The development panel of `ob run dev` on a terminal: one tab per process (server, worker,
//! watch), the output of each in its own pane, scrollable, with no endless scroll in the shell.
//!
//! The panel runs the project's `dev` script (and `ob worker` when the project has a `[queue]`)
//! as child processes, reads their output line by line and shows it. On exit the alternate screen
//! is left and nothing stays in the scrollback. `ob run dev --no-tui` prints the output as before.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, IsTerminal};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use anyhow::Result;
use ratatui::Frame;
use ratatui::crossterm::event::{
    self, Event as Term, KeyCode, KeyEvent, KeyEventKind, KeyModifiers,
};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, List, ListItem, Padding, Paragraph};

/// Most lines kept per tab.
const KEEP: usize = 10_000;

/// Whether `ob run dev` should open the panel: both ends are a terminal and nothing asked for plain
/// output.
pub fn wanted() -> bool {
    std::io::stdout().is_terminal()
        && std::io::stdin().is_terminal()
        && std::env::var_os("ORBITA_NO_TUI").is_none_or(|v| v.is_empty() || v == "0")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Running,
    /// Ended on its own with this code.
    Exited(i32),
    /// Stopped because the server failed.
    Stopped,
}

pub struct Tab {
    pub name: &'static str,
    pub command: String,
    lines: VecDeque<String>,
    /// Lines up from the bottom; 0 follows new output.
    scroll: usize,
    pub status: Status,
}

impl Tab {
    fn new(name: &'static str, command: impl Into<String>) -> Self {
        Tab {
            name,
            command: command.into(),
            lines: VecDeque::new(),
            scroll: 0,
            status: Status::Running,
        }
    }

    fn push(&mut self, line: String) {
        if self.lines.len() >= KEEP {
            self.lines.pop_front();
        }
        self.lines.push_back(line);
        if self.scroll > 0 {
            // Keep the reader's place while output keeps coming.
            self.scroll = (self.scroll + 1).min(self.lines.len().saturating_sub(1));
        }
    }

    pub fn lines(&self) -> impl Iterator<Item = &String> {
        self.lines.iter()
    }
}

/// What a process tells the panel.
pub enum Event {
    Line { tab: usize, text: String },
    Exit { tab: usize, code: i32 },
}

/// What a key asks the loop to do.
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    None,
    Quit,
}

pub struct Panel {
    pub tabs: Vec<Tab>,
    pub selected: usize,
    /// Index of the `server` tab: its failure stops the others.
    server: usize,
    watch: usize,
    pub server_failed: bool,
}

/// Removes ANSI escape sequences: a child that is not on a terminal prints none, but a script may.
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for n in chars.by_ref() {
                    if n.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
        } else if c != '\r' {
            out.push(c);
        }
    }
    out
}

impl Panel {
    /// Tabs: `server`, `worker` (only with a queue) and `watch`.
    pub fn new(with_worker: bool) -> Self {
        Self::with_commands(with_worker, "ob run dev", "ob worker")
    }

    pub fn with_commands(with_worker: bool, server_cmd: &str, worker_cmd: &str) -> Self {
        let mut tabs = vec![Tab::new("server", server_cmd)];
        if with_worker {
            tabs.push(Tab::new("worker", worker_cmd));
        }
        tabs.push(Tab::new("watch", "file watcher"));
        let watch = tabs.len() - 1;
        Panel {
            tabs,
            selected: 0,
            server: 0,
            watch,
            server_failed: false,
        }
    }

    /// Applies one event. Server output that is a `watch:` line goes to the watch tab.
    pub fn apply(&mut self, ev: Event) {
        match ev {
            Event::Line { tab, text } => {
                let text = strip_ansi(&text);
                let to = if tab == self.server && is_watch_line(&text) {
                    self.watch
                } else {
                    tab
                };
                self.tabs[to].push(text);
            }
            Event::Exit { tab, code } => {
                self.tabs[tab].status = Status::Exited(code);
                if tab == self.server {
                    self.server_failed = code != 0;
                    for (i, t) in self.tabs.iter_mut().enumerate() {
                        if i != self.server && t.status == Status::Running {
                            t.status = Status::Stopped;
                        }
                    }
                }
            }
        }
    }

    pub fn key(&mut self, k: KeyEvent, page: usize) -> Action {
        if k.kind == KeyEventKind::Release {
            return Action::None;
        }
        let n = self.tabs.len();
        let tab = &mut self.tabs[self.selected];
        match k.code {
            KeyCode::Char('q') => return Action::Quit,
            KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                return Action::Quit;
            }
            KeyCode::Char('c') => {
                tab.lines.clear();
                tab.scroll = 0;
            }
            KeyCode::Tab | KeyCode::Right => self.selected = (self.selected + 1) % n,
            KeyCode::BackTab | KeyCode::Left => self.selected = (self.selected + n - 1) % n,
            KeyCode::Char(c @ '1'..='9') if (c as usize - '1' as usize) < n => {
                self.selected = c as usize - '1' as usize;
            }
            KeyCode::Up => tab.scroll = (tab.scroll + 1).min(tab.lines.len().saturating_sub(1)),
            KeyCode::Down => tab.scroll = tab.scroll.saturating_sub(1),
            KeyCode::PageUp => {
                tab.scroll = (tab.scroll + page).min(tab.lines.len().saturating_sub(1));
            }
            KeyCode::PageDown => tab.scroll = tab.scroll.saturating_sub(page),
            KeyCode::Home => tab.scroll = tab.lines.len().saturating_sub(1),
            KeyCode::End => tab.scroll = 0,
            _ => {}
        }
        Action::None
    }

    pub fn draw(&self, f: &mut Frame) {
        let outer = Layout::vertical([Constraint::Min(5), Constraint::Length(1)]).split(f.area());
        let body = Layout::horizontal([
            Constraint::Length(1),
            Constraint::Length(18),
            Constraint::Length(1),
            Constraint::Min(24),
            Constraint::Length(1),
        ])
        .split(outer[0]);

        let items: Vec<ListItem> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let (mark, color) = match t.status {
                    Status::Running => ("●", Color::Green),
                    Status::Exited(0) => ("○", Color::DarkGray),
                    Status::Exited(_) => ("✗", Color::Red),
                    Status::Stopped => ("■", Color::Yellow),
                };
                if i == self.selected {
                    ListItem::new(Line::from(vec![Span::styled(
                        format!(" {mark} {} {} ", i + 1, t.name),
                        Style::default()
                            .fg(Color::Black)
                            .bg(Color::Cyan)
                            .add_modifier(Modifier::BOLD),
                    )]))
                    .style(Style::default().bg(Color::Cyan))
                } else {
                    ListItem::new(Line::from(vec![
                        Span::styled(format!(" {mark} "), Style::default().fg(color)),
                        Span::styled(
                            format!("{} {}", i + 1, t.name),
                            Style::default().fg(Color::Gray),
                        ),
                    ]))
                }
            })
            .collect();
        f.render_widget(
            List::new(items).block(Block::default().padding(Padding::top(1))),
            body[1],
        );

        let tab = &self.tabs[self.selected];
        let pane_block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(Color::DarkGray));
        let pane_inner = pane_block.inner(body[3]);
        f.render_widget(pane_block, body[3]);

        let pane_rows =
            Layout::vertical([Constraint::Length(2), Constraint::Min(1)]).split(pane_inner);
        let cmd_bar = Paragraph::new(Line::from(vec![Span::styled(
            format!(" {}", tab.command),
            Style::default().fg(Color::DarkGray),
        )]))
        .block(
            Block::default()
                .borders(Borders::BOTTOM)
                .border_style(Style::default().fg(Color::DarkGray)),
        );
        f.render_widget(cmd_bar, pane_rows[0]);

        let log_area = Layout::horizontal([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(pane_rows[1])[1];
        let height = log_area.height as usize;
        let total = tab.lines.len();
        let end = total.saturating_sub(tab.scroll);
        let start = end.saturating_sub(height);
        let shown: Vec<Line> = tab
            .lines
            .iter()
            .skip(start)
            .take(end - start)
            .map(|l| styled(l))
            .collect();
        f.render_widget(Paragraph::new(shown), log_area);

        let note = match tab.status {
            Status::Running if tab.scroll > 0 => {
                format!("scrolled {} up (End follows)", tab.scroll)
            }
            Status::Running => String::new(),
            Status::Exited(c) => format!("{} exited with {c}", tab.name),
            Status::Stopped => format!("{} stopped: the server ended", tab.name),
        };
        let keys = "↑/↓ scroll   ←/→ tab   c clear   End follow   q quit";
        let note = if note.is_empty() {
            String::new()
        } else {
            format!(" {note} · ")
        };
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(note, Style::default().fg(Color::Yellow)),
                Span::styled(format!(" {keys}"), Style::default().fg(Color::DarkGray)),
            ])),
            outer[1],
        );
    }
}

fn is_watch_line(text: &str) -> bool {
    let t = text.trim_start();
    ["info  watch:", "warn  watch:", "error  watch:"]
        .iter()
        .any(|p| t.starts_with(p))
}

/// Colours a line by its level word, the way the log prints it.
fn styled(line: &str) -> Line<'_> {
    let t = line.trim_start();
    let color = if t.starts_with("error") {
        Some(Color::Red)
    } else if t.starts_with("warn") {
        Some(Color::Yellow)
    } else {
        None
    };
    match color {
        Some(c) => Line::styled(line.to_string(), Style::default().fg(c)),
        None => Line::raw(line.to_string()),
    }
}

/// Starts `command` through the shell in its own process group, sending its lines and its exit.
fn spawn(tab: usize, command: &str, dir: &Path, tx: &Sender<Event>) -> Result<u32> {
    #[cfg(unix)]
    let mut cmd = {
        let mut c = Command::new("sh");
        c.arg("-c").arg(command);
        std::os::unix::process::CommandExt::process_group(&mut c, 0);
        c
    };
    #[cfg(windows)]
    let mut cmd = {
        let mut c = Command::new("cmd");
        c.arg("/C").arg(command);
        c
    };
    // The panel shows plain text; the log keeps the short id a terminal gets.
    cmd.current_dir(dir)
        .env("NO_COLOR", "1")
        .env("ORBITA_LOG_SHORT_ID", "1")
        .env("ORBITA_NO_TUI", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(d) = crate::toolchain::script_path_dir() {
        let mut paths = vec![d];
        paths.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        if let Ok(joined) = std::env::join_paths(paths) {
            cmd.env("PATH", joined);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        cmd.env(crate::toolchain::BIN_ENV, exe);
    }
    let mut child = cmd.spawn()?;
    let pid = child.id();
    for stream in [
        child
            .stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
        child
            .stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
    ]
    .into_iter()
    .flatten()
    {
        let tx = tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stream).lines().map_while(|l| l.ok()) {
                if tx.send(Event::Line { tab, text: line }).is_err() {
                    break;
                }
            }
        });
    }
    let tx = tx.clone();
    std::thread::spawn(move || {
        let code = child.wait().ok().and_then(|s| s.code()).unwrap_or(-1);
        let _ = tx.send(Event::Exit { tab, code });
    });
    Ok(pid)
}

/// Stops every process it holds when it goes out of scope, however `run` ends (an error, a panic).
struct Children(Vec<u32>);

impl Drop for Children {
    fn drop(&mut self) {
        for pid in &self.0 {
            stop(*pid);
        }
        #[cfg(unix)]
        {
            std::thread::sleep(Duration::from_millis(300));
            for pid in &self.0 {
                let _ = Command::new("kill")
                    .args(["-KILL", "--", &format!("-{pid}")])
                    .stderr(Stdio::null())
                    .status();
            }
        }
    }
}

/// Stops a process and the children it started.
fn stop(pid: u32) {
    #[cfg(unix)]
    let _ = Command::new("kill")
        .args(["-TERM", "--", &format!("-{pid}")])
        .stderr(Stdio::null())
        .status();
    #[cfg(windows)]
    let _ = Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

fn has_queue(dir: &Path) -> bool {
    crate::config::AppConfig::load_merged_toml(dir)
        .get("queue")
        .is_some()
}

/// Runs the panel until the user quits. Returns the exit code: 1 when the server failed.
pub fn run(dir: &Path, script: &str, extra: &[String]) -> Result<i32> {
    let with_worker = has_queue(dir);
    let mut full = script.to_string();
    for a in extra {
        full.push(' ');
        full.push_str(&format!("'{}'", a.replace('\'', "'\\''")));
    }
    let mut panel = Panel::with_commands(with_worker, &full, "ob worker");
    let (tx, rx): (Sender<Event>, Receiver<Event>) = mpsc::channel();
    let mut children = Children(vec![spawn(0, &full, dir, &tx)?]);
    if with_worker {
        let worker = format!("\"${{{}:-ob}}\" worker", crate::toolchain::BIN_ENV);
        children.0.push(spawn(1, &worker, dir, &tx)?);
    }

    let mut terminal = ratatui::init();
    let result = event_loop(&mut terminal, &mut panel, &rx, &children.0);
    ratatui::restore();
    drop(children);
    result?;
    Ok(if panel.server_failed { 1 } else { 0 })
}

fn event_loop(
    terminal: &mut ratatui::DefaultTerminal,
    panel: &mut Panel,
    rx: &Receiver<Event>,
    pids: &[u32],
) -> Result<()> {
    loop {
        while let Ok(ev) = rx.try_recv() {
            let server_down = matches!(ev, Event::Exit { tab: 0, .. });
            panel.apply(ev);
            if server_down {
                // A server that is gone takes the others with it.
                for pid in pids {
                    stop(*pid);
                }
            }
        }
        terminal.draw(|f| panel.draw(f))?;
        if event::poll(Duration::from_millis(60))?
            && let Term::Key(k) = event::read()?
        {
            let page = terminal.size()?.height.saturating_sub(3) as usize;
            if panel.key(k, page.max(1)) == Action::Quit {
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn line(tab: usize, text: &str) -> Event {
        Event::Line {
            tab,
            text: text.into(),
        }
    }

    fn screen(p: &Panel, w: u16, h: u16) -> String {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        t.draw(|f| p.draw(f)).unwrap();
        let buf = t.backend().buffer().clone();
        (0..h)
            .map(|y| {
                (0..w)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn the_worker_tab_exists_only_with_a_queue() {
        let names = |w| {
            Panel::new(w)
                .tabs
                .iter()
                .map(|t| t.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(names(false), ["server", "watch"]);
        assert_eq!(names(true), ["server", "worker", "watch"]);
    }

    #[test]
    fn watch_lines_of_the_server_go_to_the_watch_tab_and_colours_are_stripped() {
        let mut p = Panel::new(false);
        p.apply(line(0, " info  server listening on http://127.0.0.1:3000"));
        p.apply(line(
            0,
            "\x1b[1;32m info\x1b[0m  watch: change detected, restarting",
        ));
        assert_eq!(p.tabs[0].lines().count(), 1);
        let w = p.tabs[1].lines().next().unwrap();
        assert_eq!(w, " info  watch: change detected, restarting");
    }

    #[test]
    fn a_server_failure_stops_the_others_and_marks_them() {
        let mut p = Panel::new(true);
        p.apply(Event::Exit { tab: 0, code: 1 });
        assert!(p.server_failed);
        assert_eq!(p.tabs[0].status, Status::Exited(1));
        assert_eq!(p.tabs[1].status, Status::Stopped);
        assert_eq!(p.tabs[2].status, Status::Stopped);
        let s = screen(&p, 70, 8);
        assert!(s.contains('✗') && s.contains('■'), "{s}");
        assert!(s.contains("server exited with 1"), "{s}");
    }

    #[test]
    fn a_worker_that_ends_does_not_stop_the_server() {
        let mut p = Panel::new(true);
        p.apply(Event::Exit { tab: 1, code: 1 });
        assert!(!p.server_failed);
        assert_eq!(p.tabs[0].status, Status::Running);
    }

    #[test]
    fn keys_switch_tabs_scroll_follow_and_quit() {
        let mut p = Panel::new(true);
        for i in 0..50 {
            p.apply(line(0, &format!("line {i}")));
        }
        assert_eq!(p.key(key(KeyCode::Right), 10), Action::None);
        assert_eq!(p.selected, 1);
        p.key(key(KeyCode::Char('1')), 10);
        assert_eq!(p.selected, 0);
        p.key(key(KeyCode::Left), 10);
        assert_eq!(p.selected, 2, "wraps around");
        p.key(key(KeyCode::Char('1')), 10);
        p.key(key(KeyCode::PageUp), 10);
        assert_eq!(p.tabs[0].scroll, 10);
        let s = screen(&p, 70, 8);
        assert!(s.contains("scrolled 10 up"), "{s}");
        assert!(!s.contains("line 49"), "scrolled away from the newest: {s}");
        p.key(key(KeyCode::End), 10);
        assert_eq!(p.tabs[0].scroll, 0);
        assert!(screen(&p, 70, 8).contains("line 49"));
        assert_eq!(p.key(key(KeyCode::Char('q')), 10), Action::Quit);
        assert_eq!(
            p.key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL), 10),
            Action::Quit
        );
    }

    #[test]
    fn the_history_is_bounded_and_the_reader_keeps_their_place() {
        let mut p = Panel::new(false);
        for i in 0..(KEEP + 5) {
            p.apply(line(0, &format!("l{i}")));
        }
        assert_eq!(p.tabs[0].lines().count(), KEEP);
        p.key(key(KeyCode::PageUp), 5);
        let before = p.tabs[0].scroll;
        p.apply(line(0, "new"));
        assert_eq!(p.tabs[0].scroll, before + 1, "stays on the same line");
    }

    #[test]
    fn the_sidebar_and_footer_show_the_tabs_and_the_keys() {
        let p = Panel::new(true);
        let s = screen(&p, 90, 8);
        for needle in ["1 server", "2 worker", "3 watch", "q quit"] {
            assert!(s.contains(needle), "{needle}: {s}");
        }
    }
}
