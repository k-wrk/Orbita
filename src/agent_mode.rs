//! Agent mode: narrower permission defaults and an append-only audit log for the commands an agent runs.
//!
//! The mode is on when `ORBITA_AGENT=1` is set or `ob.toml` has `[agent] mode = true`. Outside it nothing
//! here does anything. The log records; it does not protect: a process that can write the file can also
//! delete it, and a shell can still reach whatever the operating system allows.

use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use crate::permissions::{PermissionState, Permissions};

static ACTIVE: AtomicBool = AtomicBool::new(false);

/// Where the audit log lives, relative to the project folder.
pub const LOG_PATH: &str = "storage/logs/agent.log";

/// `[agent]` in `ob.toml`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AgentConfig {
    #[serde(default)]
    pub mode: bool,
}

/// One line of the audit log.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Entry {
    pub time: String,
    pub command: String,
    pub exit: i32,
    pub duration_ms: u64,
}

/// Decides whether this process runs in agent mode and remembers it. Call once, at start.
pub fn init(project_dir: &Path) -> bool {
    let on = env_says_on(std::env::var("ORBITA_AGENT").ok().as_deref())
        || crate::manifest::Manifest::load(project_dir)
            .ok()
            .and_then(|m| m.agent)
            .is_some_and(|a| a.mode);
    ACTIVE.store(on, Ordering::Relaxed);
    on
}

pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

fn env_says_on(value: Option<&str>) -> bool {
    matches!(value.map(str::trim), Some("1" | "true" | "yes" | "on"))
}

/// Agent mode takes its permissions from `[permissions]` alone: no `--allow-*` flag, no `allow_all`, no
/// network derived from the configuration, and writes only inside the project folder.
pub fn permissions(project_dir: &Path) -> Permissions {
    let Some(cfg) = crate::manifest::Manifest::load(project_dir)
        .ok()
        .and_then(|m| m.permissions)
    else {
        return Permissions::default();
    };
    let list = |items: &[String]| -> PermissionState {
        if items.is_empty() {
            PermissionState::Denied
        } else if items.iter().any(|s| s == "*") {
            PermissionState::AllowAll
        } else {
            PermissionState::AllowList(items.to_vec())
        }
    };
    let net = match &cfg.net {
        Some(items) => list(items),
        None => PermissionState::Denied,
    };
    Permissions {
        allow_read: list(&cfg.read),
        allow_write: inside_project(&cfg.write, project_dir),
        allow_net: net,
        allow_env: list(&cfg.env),
        allow_run: list(&cfg.run),
    }
}

/// Keeps the write entries that stay in the project folder; `*` becomes the folder itself.
fn inside_project(items: &[String], project_dir: &Path) -> PermissionState {
    let canon_project = project_dir
        .canonicalize()
        .unwrap_or_else(|_| project_dir.to_path_buf());
    let mut kept: Vec<String> = Vec::new();
    for item in items {
        if item == "*" {
            kept.push(".".to_string());
            continue;
        }
        let path = Path::new(item);
        let escapes = path.components().any(|c| matches!(c, Component::ParentDir));
        let anchored = path.is_absolute()
            || path.has_root()
            || matches!(path.components().next(), Some(Component::Prefix(_)));
        let outside =
            anchored && !path.starts_with(project_dir) && !path.starts_with(&canon_project);
        if escapes || outside {
            continue;
        }
        // Resolve symlinks on the entry (or its deepest existing ancestor inside the project)
        // when the project directory exists on disk.
        let symlink_escapes = if let Ok(real_project) = project_dir.canonicalize() {
            let full = if anchored {
                path.to_path_buf()
            } else {
                project_dir.join(path)
            };
            let mut check = full.as_path();
            loop {
                if check == project_dir || check == real_project.as_path() {
                    break false;
                }
                if let Ok(canon) = check.canonicalize() {
                    break !canon.starts_with(&real_project);
                }
                match check.parent() {
                    Some(p) if !p.as_os_str().is_empty() => check = p,
                    _ => break false,
                }
            }
        } else {
            false
        };
        if !symlink_escapes {
            kept.push(item.clone());
        }
    }
    if kept.is_empty() {
        PermissionState::Denied
    } else {
        PermissionState::AllowList(kept)
    }
}

/// The hint that replaces "run again with --allow-*" while the mode is on.
pub fn hint(kind: &str, target: &str) -> String {
    let example = match kind {
        "net" => format!("net = [\"{}\"]", host_of(target)),
        "write" => "write = [\"storage\"]".to_string(),
        other => format!("{other} = [\"{target}\"]"),
    };
    format!(
        "Agent mode takes permissions from ob.toml only: add `{example}` to [permissions] in ob.toml{}",
        if kind == "write" {
            " (writes stay inside the project folder)"
        } else {
            ""
        }
    )
}

/// `host:port` of a URL, or the text itself when it is not one: what a `net` entry names.
fn host_of(target: &str) -> &str {
    let rest = target.split_once("://").map_or(target, |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    authority.rsplit('@').next().unwrap_or(authority)
}

/// Agent mode does not take permissions from the command line.
pub fn refuse_allow_flags(args: &[String]) -> Result<()> {
    for arg in args {
        if arg == "-A" || arg == "--allow-all" || arg.starts_with("--allow-") {
            let flag = arg.split('=').next().unwrap_or(arg);
            bail!(
                "agent mode does not accept `{flag}`: permissions come from [permissions] in ob.toml. \
                 Add the entry there (for example `net = [\"api.example.com\"]`) and run again"
            );
        }
    }
    Ok(())
}

// ---- the audit log ----------------------------------------------------------------------------

/// Flags that take no value, so the word after them is a real argument and stays visible.
const BOOLEAN_FLAGS: &[&str] = &[
    "--yes",
    "-y",
    "--dry-run",
    "--json",
    "--force",
    "--watch",
    "--no-tui",
    "--update",
    "--web",
    "--api",
    "--cli",
    "--agent",
    "--no-agent",
    "--solid",
    "--no-backup",
    "--compile",
    "--check",
    "--help",
    "-h",
    "--version",
    "-V",
    "--quiet",
    "-q",
    "--verbose",
    "-v",
    "--keep-going",
];

/// A command line fit for a log: flag values, `NAME=value` words and the password of a URL are masked.
pub fn mask_command(args: &[String]) -> String {
    let mut out: Vec<String> = vec!["ob".to_string()];
    let mut after_value_flag = false;
    for arg in args.iter().skip(1) {
        if after_value_flag {
            out.push("***".to_string());
            after_value_flag = false;
            continue;
        }
        if let Some(rest) = arg.strip_prefix("--").filter(|r| r.contains('=')) {
            let name = rest.split('=').next().unwrap_or("");
            out.push(format!("--{name}=***"));
        } else if arg.starts_with('-') && arg.len() > 1 {
            after_value_flag = !BOOLEAN_FLAGS.contains(&arg.as_str());
            out.push(arg.clone());
        } else if let Some((name, _)) = arg.split_once('=').filter(|(n, _)| !n.contains("://")) {
            out.push(format!("{name}=***"));
        } else {
            out.push(mask_url(arg));
        }
    }
    out.join(" ")
}

/// `postgres://user:secret@host/db` becomes `postgres://user:***@host/db`.
pub fn mask_url(text: &str) -> String {
    let Some(start) = text.find("://") else {
        return text.to_string();
    };
    let rest = &text[start + 3..];
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let Some(at) = authority.rfind('@') else {
        return text.to_string();
    };
    let userinfo = &authority[..at];
    match userinfo.split_once(':') {
        Some((user, _)) => format!("{}://{user}:***@{}", &text[..start], &rest[at + 1..]),
        None => text.to_string(),
    }
}

/// `2026-12-17T10:15:02Z` for a Unix time in seconds.
pub fn timestamp(secs: i64) -> String {
    let (y, m, d) = crate::runtime::time::civil_from_days(secs.div_euclid(86400));
    let rem = secs.rem_euclid(86400);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

fn log_file(project_dir: &Path) -> PathBuf {
    project_dir.join(LOG_PATH)
}

/// Appends one line. Only for a project folder (one with `ob.toml`); a failure is a warning, not an error.
pub fn record(project_dir: &Path, args: &[String], exit: i32, duration_ms: u64) {
    if !project_dir.join("ob.toml").is_file() {
        return;
    }
    let entry = Entry {
        time: timestamp(now_secs()),
        command: mask_command(args),
        exit,
        duration_ms,
    };
    if let Err(err) = append(project_dir, &log_file(project_dir), &entry) {
        eprintln!("warning: could not write the agent log: {err}");
    }
}

fn append(project_dir: &Path, path: &Path, entry: &Entry) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
        if let (Ok(canon_proj), Ok(canon_parent)) =
            (project_dir.canonicalize(), parent.canonicalize())
            && !canon_parent.starts_with(&canon_proj)
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "refusing to write agent log outside the project directory",
            ));
        }
    }
    if let Ok(meta) = std::fs::symlink_metadata(path)
        && meta.file_type().is_symlink()
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "refusing to write agent log through a symlink",
        ));
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    let mut line = serde_json::to_string(entry).map_err(std::io::Error::other)?;
    line.push('\n');
    file.write_all(line.as_bytes())
}

/// The log, newest first. A line that is not a log entry is skipped.
pub fn read_entries(project_dir: &Path) -> Vec<Entry> {
    let text = std::fs::read_to_string(log_file(project_dir)).unwrap_or_default();
    let mut entries: Vec<Entry> = text
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    entries.reverse();
    entries
}

/// `ob agent log`.
pub fn show_log(project_dir: &Path, json: bool) -> Result<()> {
    let entries = read_entries(project_dir);
    if json {
        let doc = serde_json::json!({ "ok": true, "items": entries });
        println!("{}", serde_json::to_string_pretty(&doc)?);
        return Ok(());
    }
    if entries.is_empty() {
        println!("No agent commands logged yet ({LOG_PATH}).");
        return Ok(());
    }
    for e in entries {
        println!(
            "{}  exit {:<3} {:>6}ms  {}",
            e.time, e.exit, e.duration_ms, e.command
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn the_mode_is_on_for_a_set_variable_only() {
        assert!(env_says_on(Some("1")));
        assert!(env_says_on(Some("true")));
        assert!(!env_says_on(Some("0")));
        assert!(!env_says_on(Some("")));
        assert!(!env_says_on(None));
    }

    #[test]
    fn flag_values_words_with_equals_and_url_passwords_are_masked() {
        let line = mask_command(&args(&[
            "ob",
            "db",
            "migrate",
            "--yes",
            "--url",
            "secret",
            "--token=abc",
            "KEY=v",
            "postgres://u:pw@h/db",
            "plain",
        ]));
        assert_eq!(
            line,
            "ob db migrate --yes --url *** --token=*** KEY=*** postgres://u:***@h/db plain"
        );
        assert!(!line.contains("pw") && !line.contains("secret") && !line.contains("abc"));
    }

    #[test]
    fn a_url_without_a_password_is_left_alone() {
        assert_eq!(
            mask_url("https://user@example.com/x"),
            "https://user@example.com/x"
        );
        assert_eq!(
            mask_url("https://example.com/a?x=1"),
            "https://example.com/a?x=1"
        );
        assert_eq!(
            mask_url("postgres://u:p@h:5432/db?ssl=1"),
            "postgres://u:***@h:5432/db?ssl=1"
        );
    }

    #[test]
    fn a_time_is_written_in_utc_with_a_z() {
        assert_eq!(timestamp(0), "1970-01-01T00:00:00Z");
        assert_eq!(timestamp(1_781_000_000), "2026-06-09T10:13:20Z");
    }

    #[test]
    fn writes_stay_inside_the_project() {
        let project = Path::new("/work/app");
        let state = inside_project(
            &args(&["storage", "../other", "/etc", "/work/app/public", "*"]),
            project,
        );
        assert_eq!(
            state,
            PermissionState::AllowList(args(&["storage", "/work/app/public", "."]))
        );
        assert_eq!(
            inside_project(&args(&["/etc"]), project),
            PermissionState::Denied
        );
    }

    #[test]
    fn the_net_hint_names_a_host_and_not_a_url() {
        assert_eq!(host_of("http://127.0.0.1:3000/path?x=1"), "127.0.0.1:3000");
        assert_eq!(host_of("https://u:p@api.example.com/x"), "api.example.com");
        assert_eq!(host_of("db.example.com:5432"), "db.example.com:5432");
        assert!(hint("net", "https://api.example.com/v1").contains("net = [\"api.example.com\"]"));
    }

    #[test]
    fn permission_flags_are_refused() {
        assert!(refuse_allow_flags(&args(&["ob", "run", "-A"])).is_err());
        assert!(refuse_allow_flags(&args(&["ob", "run", "--allow-net=a.b"])).is_err());
        assert!(refuse_allow_flags(&args(&["ob", "run", "x.tyl"])).is_ok());
    }
}
