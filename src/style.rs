//! Terminal colors for the `ob` command line.
//!
//! Colors are on only when the stream is a terminal, and the usual switches are honoured:
//! `NO_COLOR` turns them off, `CLICOLOR_FORCE` / `FORCE_COLOR` turn them on for a pipe (a CI log that
//! renders ANSI), `CLICOLOR=0` and `TERM=dumb` turn them off. Output that is piped or redirected
//! stays plain text, so `ob routes | grep` and the tests see no escape codes.

use std::fmt::Display;
use std::io::IsTerminal;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

/// `--color`: set once at start-up, before the first `Style` is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum ColorChoice {
    /// Colors on a terminal, honouring `NO_COLOR`, `CLICOLOR` and `FORCE_COLOR`.
    Auto,
    /// Colors even in a pipe.
    Always,
    /// Never.
    Never,
}

static CHOICE: AtomicU8 = AtomicU8::new(0);

pub fn set_choice(c: ColorChoice) {
    CHOICE.store(c as u8, Ordering::Relaxed);
}

pub fn choice() -> ColorChoice {
    match CHOICE.load(Ordering::Relaxed) {
        1 => ColorChoice::Always,
        2 => ColorChoice::Never,
        _ => ColorChoice::Auto,
    }
}

/// Reads `--color <when>` / `--color=<when>` from the raw arguments, so it applies to the parser's own output
/// (`--help`, usage errors) as well.
pub fn choice_from_args(args: &[String]) -> Option<ColorChoice> {
    let mut it = args.iter().skip(1);
    while let Some(a) = it.next() {
        if a == "--" {
            break;
        }
        let v = if let Some(v) = a.strip_prefix("--color=") {
            v
        } else if a == "--color" {
            it.next()?.as_str()
        } else {
            continue;
        };
        return match v {
            "always" => Some(ColorChoice::Always),
            "never" => Some(ColorChoice::Never),
            "auto" => Some(ColorChoice::Auto),
            _ => None,
        };
    }
    None
}

/// What the environment says, so the decision can be tested without touching the real one.
#[derive(Debug, Default, Clone, Copy)]
pub struct Env {
    /// `NO_COLOR` is set and not empty.
    pub no_color: bool,
    /// `CLICOLOR_FORCE` or `FORCE_COLOR` is set to something other than `0`.
    pub force: bool,
    /// `CLICOLOR=0`.
    pub clicolor_off: bool,
    /// `TERM=dumb`.
    pub dumb_term: bool,
    /// The stream is a terminal.
    pub is_tty: bool,
    /// `--color always` (true) or `--color never` (false) overrides everything, `NO_COLOR` included.
    pub flag: Option<bool>,
}

impl Env {
    fn read(is_tty: bool) -> Self {
        let set = |k: &str| std::env::var(k).is_ok_and(|v| !v.is_empty());
        let on = |k: &str| std::env::var(k).is_ok_and(|v| !v.is_empty() && v != "0");
        Env {
            no_color: set("NO_COLOR"),
            force: on("CLICOLOR_FORCE") || on("FORCE_COLOR"),
            clicolor_off: std::env::var("CLICOLOR").is_ok_and(|v| v == "0"),
            dumb_term: std::env::var("TERM").is_ok_and(|v| v == "dumb"),
            is_tty,
            flag: match choice() {
                ColorChoice::Always => Some(true),
                ColorChoice::Never => Some(false),
                ColorChoice::Auto => None,
            },
        }
    }
}

/// Whether colors are wanted. `--color` wins, then `NO_COLOR`, over everything, then a force switch, then the terminal.
pub fn decide(env: Env) -> bool {
    if let Some(on) = env.flag {
        return on;
    }
    if env.no_color {
        return false;
    }
    if env.force {
        return true;
    }
    if env.clicolor_off || env.dumb_term {
        return false;
    }
    env.is_tty
}

/// Paints text for one output stream. `Style::stdout()` and `Style::stderr()` look at the real
/// stream and environment once; `Style::plain()` never paints.
#[derive(Debug, Clone, Copy)]
pub struct Style {
    on: bool,
}

impl Style {
    pub fn stdout() -> Self {
        static ON: OnceLock<bool> = OnceLock::new();
        Style {
            on: *ON.get_or_init(|| decide(Env::read(std::io::stdout().is_terminal()))),
        }
    }

    pub fn stderr() -> Self {
        static ON: OnceLock<bool> = OnceLock::new();
        Style {
            on: *ON.get_or_init(|| decide(Env::read(std::io::stderr().is_terminal()))),
        }
    }

    pub const fn plain() -> Self {
        Style { on: false }
    }

    /// Always paints: for tests of the colored output.
    pub const fn colored() -> Self {
        Style { on: true }
    }

    pub fn is_on(&self) -> bool {
        self.on
    }

    /// `text` wrapped in the SGR `code` (`"1;31"` is bold red), or as it is when colors are off.
    pub fn paint(&self, code: &str, text: impl Display) -> String {
        if self.on {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_string()
        }
    }

    pub fn bold(&self, t: impl Display) -> String {
        self.paint("1", t)
    }
    pub fn dim(&self, t: impl Display) -> String {
        self.paint("2", t)
    }
    pub fn red(&self, t: impl Display) -> String {
        self.paint("31", t)
    }
    pub fn green(&self, t: impl Display) -> String {
        self.paint("32", t)
    }
    pub fn yellow(&self, t: impl Display) -> String {
        self.paint("33", t)
    }
    pub fn blue(&self, t: impl Display) -> String {
        self.paint("34", t)
    }
    pub fn cyan(&self, t: impl Display) -> String {
        self.paint("36", t)
    }
    pub fn bold_red(&self, t: impl Display) -> String {
        self.paint("1;31", t)
    }
    pub fn bold_green(&self, t: impl Display) -> String {
        self.paint("1;32", t)
    }
    pub fn bold_yellow(&self, t: impl Display) -> String {
        self.paint("1;33", t)
    }
    pub fn bold_blue(&self, t: impl Display) -> String {
        self.paint("1;34", t)
    }
    pub fn bold_cyan(&self, t: impl Display) -> String {
        self.paint("1;36", t)
    }
}

/// Turns on ANSI escape processing for the console on Windows (older consoles print the codes as text
/// otherwise). Safe to call more than once; does nothing elsewhere.
#[cfg(windows)]
pub fn enable_ansi() {
    use std::os::windows::io::AsRawHandle;
    unsafe extern "system" {
        fn GetConsoleMode(handle: *mut core::ffi::c_void, mode: *mut u32) -> i32;
        fn SetConsoleMode(handle: *mut core::ffi::c_void, mode: u32) -> i32;
    }
    const ENABLE_VIRTUAL_TERMINAL_PROCESSING: u32 = 0x0004;
    for handle in [
        std::io::stdout().as_raw_handle(),
        std::io::stderr().as_raw_handle(),
    ] {
        let mut mode = 0u32;
        // SAFETY: the handles are the process's own standard streams; a failure (not a console) is ignored.
        unsafe {
            if GetConsoleMode(handle.cast(), &mut mode) != 0 {
                SetConsoleMode(handle.cast(), mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING);
            }
        }
    }
}

#[cfg(not(windows))]
pub fn enable_ansi() {}

/// The words of the command line in one place, so every command paints the same thing the same way.
pub fn heading(text: impl Display) -> String {
    Style::stdout().bold(text)
}

/// `  + path`: a file that was created.
pub fn created(path: impl Display) {
    let st = Style::stdout();
    println!("  {} {}", st.green("+"), st.cyan(path));
}

/// `  ~ path`: a file that was changed.
pub fn modified(path: impl Display) {
    let st = Style::stdout();
    println!("  {} {}", st.yellow("~"), st.cyan(path));
}

/// `  = path (note)`: a file that was left as it is.
pub fn kept(path: impl Display, note: impl Display) {
    let st = Style::stdout();
    println!("  {} {} {}", st.dim("="), st.cyan(path), st.dim(note));
}

/// `ob config show` output with the TOML told apart: sections in bold cyan, keys in cyan,
/// strings green, numbers and booleans yellow, comments dimmed and masked secrets in bold red.
pub fn toml(text: &str) -> String {
    let st = Style::stdout();
    if !st.is_on() {
        return text.to_string();
    }
    text.lines()
        .map(|line| toml_line(&st, line))
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

fn toml_line(st: &Style, line: &str) -> String {
    let trimmed = line.trim_start();
    let indent = &line[..line.len() - trimmed.len()];
    if trimmed.starts_with('#') {
        return format!("{indent}{}", st.dim(trimmed));
    }
    if trimmed.starts_with('[') {
        return format!("{indent}{}", st.bold_cyan(trimmed));
    }
    match trimmed.split_once(" = ") {
        Some((key, value)) => format!("{indent}{} = {}", st.cyan(key), toml_value(st, value)),
        None => format!("{indent}{}", toml_value(st, trimmed)),
    }
}

fn toml_value(st: &Style, value: &str) -> String {
    let v = value.trim();
    if v == "\"***\"" {
        st.bold_red(value)
    } else if v.starts_with('"') || v.starts_with('\'') {
        st.green(value)
    } else if v == "true" || v == "false" || v.parse::<f64>().is_ok() {
        st.yellow(value)
    } else {
        value.to_string()
    }
}

/// A line that reports success.
pub fn ok(text: impl Display) -> String {
    Style::stdout().green(text)
}

/// A line that reports something to look at.
pub fn warn(text: impl Display) -> String {
    Style::stdout().yellow(text)
}

/// The candidate closest to `name` when it is near enough to be a typo (a few edits), for a
/// `did you mean` line.
pub fn closest<'a>(name: &str, candidates: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let limit = (name.chars().count() / 3).clamp(2, 3);
    candidates
        .into_iter()
        .map(|c| (edit_distance(name, c), c))
        .filter(|(d, _)| *d <= limit)
        .min_by_key(|(d, _)| *d)
        .map(|(_, c)| c)
}

fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cur = row[j + 1];
            row[j + 1] = (prev + usize::from(ca != *cb)).min(row[j] + 1).min(cur + 1);
            prev = cur;
        }
    }
    row[b.len()]
}

/// ` Did you mean `x`?` for the end of an error, or nothing.
pub fn did_you_mean<'a>(name: &str, candidates: impl IntoIterator<Item = &'a str>) -> String {
    match closest(name, candidates) {
        Some(c) => format!("\n  did you mean `{c}`?"),
        None => String::new(),
    }
}

/// `\n  did you mean `src/main.tyl`?` when `path` does not exist but a file next to it has almost the
/// same name (a typo); nothing otherwise. Shown relative to the current directory.
pub fn missing_file_hint(path: &std::path::Path) -> String {
    if path.exists() {
        return String::new();
    }
    let (Some(dir), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else {
        return String::new();
    };
    let Ok(read) = std::fs::read_dir(dir) else {
        return String::new();
    };
    let names: Vec<String> = read
        .flatten()
        .filter_map(|e| e.file_name().to_str().map(String::from))
        .collect();
    match closest(name, names.iter().map(String::as_str)) {
        Some(found) => {
            let full = dir.join(found);
            let shown = std::env::current_dir()
                .ok()
                .and_then(|cwd| {
                    let cwd = cwd.canonicalize().unwrap_or(cwd);
                    let full = full.canonicalize().unwrap_or_else(|_| full.clone());
                    full.strip_prefix(&cwd).ok().map(|p| p.to_path_buf())
                })
                .unwrap_or(full);
            format!(
                "\n  did you mean `{}`?",
                shown.display().to_string().replace('\\', "/")
            )
        }
        None => String::new(),
    }
}

/// Reads a source file; when it is missing, the error names the neighbour that was probably meant.
pub fn read_source(path: &std::path::Path) -> anyhow::Result<String> {
    std::fs::read_to_string(path).map_err(|e| {
        anyhow::anyhow!(
            "failed to read '{}': {e}{}",
            path.display(),
            missing_file_hint(path)
        )
    })
}

/// A line of guidance, such as the next command to run: dimmed, with `backticked` commands in cyan.
pub fn hint(text: impl Display) -> String {
    let st = Style::stdout();
    if !st.is_on() {
        return text.to_string();
    }
    let text = text.to_string();
    let mut out = String::new();
    for (i, part) in text.split('`').enumerate() {
        if i % 2 == 1 {
            out.push_str(&st.cyan(part));
        } else {
            out.push_str(&st.dim(part));
        }
    }
    out
}

/// The HTTP method of a route, colored by what it does.
pub fn method(st: &Style, m: &str, width: usize) -> String {
    let padded = format!("{m:<width$}");
    match m {
        "GET" | "HEAD" => st.green(padded),
        "POST" => st.yellow(padded),
        "PUT" | "PATCH" => st.blue(padded),
        "DELETE" => st.red(padded),
        _ => st.dim(padded),
    }
}

/// An HTTP status code, colored by class.
pub fn status_code(st: &Style, code: u16) -> String {
    match code {
        200..=299 => st.green(code),
        300..=399 => st.cyan(code),
        400..=499 => st.yellow(code),
        500..=599 => st.bold_red(code),
        _ => st.dim(code),
    }
}

/// One status line on stderr that the caller redraws at points of its own choosing (no thread, so
/// nothing races with what is printed on stdout between two calls). It draws only on a terminal
/// with colors on: a pipe and a CI log see nothing.
pub struct Progress {
    live: bool,
}

impl Progress {
    pub fn new() -> Self {
        let st = Style::stderr();
        Progress {
            live: st.is_on() && std::io::stderr().is_terminal(),
        }
    }

    /// A status line that never draws.
    pub fn default_off() -> Self {
        Progress { live: false }
    }

    /// `[3/10] text`, replacing the previous status line.
    pub fn show(&self, done: usize, total: usize, text: impl Display) {
        if self.live {
            let st = Style::stderr();
            eprint!(
                "\r\x1b[2K{} {text}",
                st.dim(format!("[{}/{}]", done + 1, total))
            );
        }
    }

    /// Wipes the status line, before the caller prints its own lines.
    pub fn clear(&self) {
        if self.live {
            eprint!("\r\x1b[2K");
        }
    }
}

impl Drop for Progress {
    fn drop(&mut self) {
        self.clear();
    }
}

impl Default for Progress {
    fn default() -> Self {
        Self::new()
    }
}

/// A spinner on stderr for a slow step. It draws only on a terminal with colors on, so a pipe and a CI log see
/// nothing at all (the caller prints its own result line).
pub struct Spinner {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Spinner {
    pub fn start(message: impl Into<String>) -> Self {
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let st = Style::stderr();
        let live = st.is_on() && std::io::stderr().is_terminal();
        let handle = if live {
            let stop = stop.clone();
            let message = message.into();
            Some(std::thread::spawn(move || {
                let frames = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
                let mut i = 0;
                while !stop.load(Ordering::Relaxed) {
                    eprint!("\r{} {message}", st.cyan(frames[i % frames.len()]));
                    i += 1;
                    std::thread::sleep(std::time::Duration::from_millis(80));
                }
                eprint!("\r\x1b[2K");
            }))
        } else {
            None
        };
        Spinner { stop, handle }
    }

    pub fn finish(mut self) {
        self.halt();
    }

    fn halt(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for Spinner {
    fn drop(&mut self) {
        self.halt();
    }
}

/// How `ob --help` and the usage errors are painted.
pub const CLAP_STYLES: clap::builder::Styles = {
    use clap::builder::styling::{AnsiColor, Effects, Styles};
    Styles::styled()
        .header(AnsiColor::Green.on_default().effects(Effects::BOLD))
        .usage(AnsiColor::Green.on_default().effects(Effects::BOLD))
        .literal(AnsiColor::Cyan.on_default().effects(Effects::BOLD))
        .placeholder(AnsiColor::Yellow.on_default())
        .error(AnsiColor::Red.on_default().effects(Effects::BOLD))
        .valid(AnsiColor::Green.on_default())
        .invalid(AnsiColor::Yellow.on_default().effects(Effects::BOLD))
};

/// The level of a status line printed by `ob run` and the other long-running commands.
#[derive(Debug, Clone, Copy)]
pub enum Level {
    Info,
    Warn,
    Error,
}

/// One status line in the same columns as the request log: the level in a fixed 5-character
/// column, then the text. ` info  server listening on http://127.0.0.1:3000`.
pub fn log_line(st: &Style, level: Level, text: impl Display) -> String {
    let label = match level {
        Level::Info => st.bold_green(" info"),
        Level::Warn => st.bold_yellow(" warn"),
        Level::Error => st.bold_red("error"),
    };
    format!("{label}  {text}")
}

/// Prints one ` info ` status line to stdout.
pub fn print_info(text: impl Display) {
    println!("{}", log_line(&Style::stdout(), Level::Info, text));
}

/// `ob 0.9.26 · dev · config.dev.toml`: the first line of `ob run` on a terminal.
pub fn run_banner(st: &Style, project_dir: &std::path::Path) -> String {
    let (env, file) = crate::config_profile::active_profile(project_dir);
    let file = file.unwrap_or_else(|| "config.toml".to_string());
    st.dim(format!("ob {} · {env} · {file}", env!("CARGO_PKG_VERSION")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(f: impl FnOnce(&mut Env)) -> Env {
        let mut e = Env::default();
        f(&mut e);
        e
    }

    #[test]
    fn a_terminal_gets_colors_and_a_pipe_does_not() {
        assert!(decide(env(|e| e.is_tty = true)));
        assert!(!decide(env(|_| {})));
    }

    #[test]
    fn no_color_beats_everything() {
        assert!(!decide(env(|e| {
            e.no_color = true;
            e.is_tty = true;
            e.force = true;
        })));
    }

    #[test]
    fn force_colors_a_pipe_and_the_off_switches_win_on_a_terminal() {
        assert!(decide(env(|e| e.force = true)));
        assert!(!decide(env(|e| {
            e.is_tty = true;
            e.clicolor_off = true;
        })));
        assert!(!decide(env(|e| {
            e.is_tty = true;
            e.dumb_term = true;
        })));
    }

    #[test]
    fn status_lines_share_the_level_column() {
        let p = Style::plain();
        assert_eq!(log_line(&p, Level::Info, "hi"), " info  hi");
        assert_eq!(log_line(&p, Level::Warn, "hi"), " warn  hi");
        assert_eq!(log_line(&p, Level::Error, "hi"), "error  hi");
        assert_eq!(
            log_line(&Style::colored(), Level::Info, "x"),
            "\x1b[1;32m info\x1b[0m  x"
        );
    }

    #[test]
    fn the_color_flag_beats_the_environment() {
        assert!(decide(env(|e| {
            e.flag = Some(true);
            e.no_color = true;
        })));
        assert!(!decide(env(|e| {
            e.flag = Some(false);
            e.is_tty = true;
            e.force = true;
        })));
    }

    #[test]
    fn the_color_flag_is_read_from_the_raw_arguments() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            choice_from_args(&a(&["ob", "--color", "never", "doctor"])),
            Some(ColorChoice::Never)
        );
        assert_eq!(
            choice_from_args(&a(&["ob", "doctor", "--color=always"])),
            Some(ColorChoice::Always)
        );
        assert_eq!(
            choice_from_args(&a(&["ob", "run", "--", "--color=never"])),
            None
        );
        assert_eq!(choice_from_args(&a(&["ob", "doctor"])), None);
    }

    #[test]
    fn methods_and_statuses_are_painted_by_class() {
        let p = Style::plain();
        assert_eq!(method(&p, "GET", 6), "GET   ");
        assert_eq!(status_code(&p, 404), "404");
        let c = Style::colored();
        assert!(method(&c, "DELETE", 6).starts_with("\x1b[31m"));
        assert!(status_code(&c, 500).starts_with("\x1b[1;31m"));
    }

    #[test]
    fn plain_style_returns_the_text_untouched() {
        assert_eq!(Style::plain().bold_red("x"), "x");
        assert_eq!(Style::colored().bold_red("x"), "\x1b[1;31mx\x1b[0m");
    }

    #[test]
    fn closest_finds_a_typo_and_ignores_the_unrelated() {
        let names = ["build", "test", "deploy"];
        assert_eq!(closest("biuld", names), Some("build"));
        assert_eq!(closest("tset", names), Some("test"));
        assert_eq!(closest("zzzzzz", names), None);
        assert!(did_you_mean("deplyo", names).contains("`deploy`"));
    }

    #[test]
    fn a_mistyped_file_name_gets_the_neighbour() {
        let dir = std::env::temp_dir().join(format!("ob-style-hint-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("main.tyl"), "").unwrap();
        assert!(missing_file_hint(&dir.join("mian.tyl")).contains("main.tyl"));
        assert_eq!(missing_file_hint(&dir.join("main.tyl")), "");
        assert_eq!(missing_file_hint(&dir.join("zzzzzzzz.tyl")), "");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
