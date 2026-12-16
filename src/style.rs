//! Terminal colors for the `ob` command line.
//!
//! Colors are on only when the stream is a terminal, and the usual switches are honoured:
//! `NO_COLOR` turns them off, `CLICOLOR_FORCE` / `FORCE_COLOR` turn them on for a pipe (a CI log that
//! renders ANSI), `CLICOLOR=0` and `TERM=dumb` turn them off. Output that is piped or redirected
//! stays plain text, so `ob routes | grep` and the tests see no escape codes.

use std::fmt::Display;
use std::io::IsTerminal;
use std::sync::OnceLock;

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
        }
    }
}

/// Whether colors are wanted. `NO_COLOR` wins over everything, then a force switch, then the terminal.
pub fn decide(env: Env) -> bool {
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

/// `ob 0.9.17 · dev · config.dev.toml`: the first line of `ob run` on a terminal.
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
    fn plain_style_returns_the_text_untouched() {
        assert_eq!(Style::plain().bold_red("x"), "x");
        assert_eq!(Style::colored().bold_red("x"), "\x1b[1;31mx\x1b[0m");
    }
}
