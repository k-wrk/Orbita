use std::path::Path;
use std::process::Stdio;

use thiserror::Error;
use tokio::process::Command;

use crate::lockfile::Lockfile;
use crate::manifest::Manifest;
use crate::pkg_cache::{GlobalCache, packages_dir};
use crate::spec::PackageSpec;

#[derive(Debug, Error)]
pub enum RunnerError {
    #[error("script '{name}' not found in [scripts] in ob.toml{available}")]
    ScriptNotFound { name: String, available: String },

    #[error("failed to execute script '{name}': {source}")]
    Execution {
        name: String,
        #[source]
        source: std::io::Error,
    },
}

/// Runs a script defined in `[scripts]` of `abi.toml`, injecting `ABI_PACKAGES_DIR`
/// and passing extra arguments to the system shell.
pub async fn run_script(
    project_dir: &Path,
    manifest: &Manifest,
    script_name: &str,
    extra_args: &[String],
) -> Result<i32, RunnerError> {
    let Some(script_cmd) = manifest.scripts.get(script_name) else {
        let available = if manifest.scripts.is_empty() {
            String::from(" (no scripts defined)")
        } else {
            let names: Vec<&str> = manifest.scripts.keys().map(String::as_str).collect();
            format!(
                "\n  available scripts: {}{}",
                names.join(", "),
                crate::style::did_you_mean(script_name, names.iter().copied())
            )
        };
        return Err(RunnerError::ScriptNotFound {
            name: script_name.to_string(),
            available,
        });
    };

    let abs_packages_dir = match project_dir.canonicalize() {
        Ok(abs_root) => packages_dir(&abs_root),
        Err(_) => packages_dir(project_dir),
    };

    for arg in extra_args {
        if arg.contains(['\r', '\n', '\0']) {
            return Err(RunnerError::Execution {
                name: script_name.to_string(),
                source: std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "script arguments cannot contain newline or NUL characters",
                ),
            });
        }
    }

    let full_command = build_shell_command(script_cmd, extra_args);

    #[cfg(unix)]
    let mut cmd = {
        let mut c = Command::new("sh");
        c.arg("-c").arg(&full_command);
        c
    };

    #[cfg(windows)]
    let mut cmd = {
        let mut c = Command::new("cmd");
        c.arg("/C").arg(&full_command);
        c
    };

    // `ob` inside a script is the binary that runs the script, not whichever one is first in PATH.
    if let Some(dir) = crate::toolchain::script_path_dir() {
        let mut paths = vec![dir];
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

    // Ctrl+C reaches the script and this process together (same terminal group). This process stays
    // until the script ends, so the shell prompt does not come back while the script is still
    // finishing its work and printing.
    let _interrupt = IgnoreInterrupt::new();

    let execution = |source| RunnerError::Execution {
        name: script_name.to_string(),
        source,
    };
    let mut child = cmd
        .current_dir(project_dir)
        .env("OB_PACKAGES_DIR", &abs_packages_dir)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(execution)?;

    // `kill <pid of ob run start>` used to end this process and leave the server it started running, holding the
    // port. A termination signal now goes on to the script, and this process waits for it to end.
    #[cfg(unix)]
    let status = {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate()).ok();
        let mut hup = signal(SignalKind::hangup()).ok();
        let pid = child.id();
        loop {
            tokio::select! {
                status = child.wait() => break status.map_err(execution)?,
                _ = async { match term.as_mut() { Some(s) => { s.recv().await; } None => std::future::pending().await } } => {
                    forward_signal(pid, libc::SIGTERM);
                }
                _ = async { match hup.as_mut() { Some(s) => { s.recv().await; } None => std::future::pending().await } } => {
                    forward_signal(pid, libc::SIGHUP);
                }
            }
        }
    };
    #[cfg(not(unix))]
    let status = child.wait().await.map_err(execution)?;

    Ok(exit_code(&status))
}

#[cfg(unix)]
fn forward_signal(pid: Option<u32>, sig: i32) {
    if let Some(pid) = pid {
        // SAFETY: `kill` only sends a signal to a process id this process started.
        unsafe {
            libc::kill(pid as i32, sig);
        }
    }
}

/// The exit code of a script; a script stopped by a signal reports `128 + signal`, as a shell does.
fn exit_code(status: &std::process::ExitStatus) -> i32 {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return 128 + sig;
        }
    }
    status.code().unwrap_or(1)
}

/// While alive, Ctrl+C does not end this process (the script gets it and decides).
struct IgnoreInterrupt {
    #[cfg(unix)]
    _signal: Option<tokio::signal::unix::Signal>,
    #[cfg(not(unix))]
    _task: tokio::task::JoinHandle<()>,
}

impl IgnoreInterrupt {
    fn new() -> Self {
        #[cfg(unix)]
        {
            IgnoreInterrupt {
                _signal: tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
                    .ok(),
            }
        }
        #[cfg(not(unix))]
        {
            IgnoreInterrupt {
                _task: tokio::spawn(async {
                    loop {
                        let _ = tokio::signal::ctrl_c().await;
                    }
                }),
            }
        }
    }
}

#[cfg(not(unix))]
impl Drop for IgnoreInterrupt {
    fn drop(&mut self) {
        self._task.abort();
    }
}

/// Prints a clean tree of declared dependencies, versions, status and SHA-256 prefix.
pub fn print_tree(
    project_dir: &Path,
    manifest: &Manifest,
    lockfile: &Lockfile,
    cache: &GlobalCache,
    json: bool,
) {
    let st = crate::style::Style::stdout();
    let mut rows: Vec<serde_json::Value> = Vec::new();
    if !json {
        println!(
            "{} {}",
            st.bold(&manifest.package.name),
            st.dim(format!("v{}", manifest.package.version))
        );
    }

    if manifest.dependencies.is_empty() {
        if json {
            println!(
                "{}",
                serde_json::json!({ "name": manifest.package.name, "version": manifest.package.version, "dependencies": [] })
            );
        } else {
            println!("└── {}", st.dim("(no dependencies declared)"));
        }
        return;
    }

    let pkg_dir = packages_dir(project_dir);
    let total = manifest.dependencies.len();

    for (idx, (alias, raw_spec)) in manifest.dependencies.iter().enumerate() {
        let branch = if idx + 1 == total {
            "└──"
        } else {
            "├──"
        };

        let parsed = PackageSpec::parse(raw_spec).ok();
        let locked = lockfile.get(alias);

        let (status, hash_info) = match (parsed.as_ref(), locked) {
            (Some(spec), Some(entry)) if entry.matches_spec(&spec.source(), &spec.reference) => {
                let in_cache = cache.has_package(&spec.owner, &spec.repo, &entry.sha256);
                let materialized = pkg_dir.join(alias).is_dir();

                let status = match (in_cache, materialized) {
                    (true, true) => "synced",
                    (true, false) => "cached",
                    (false, true) => "local (uncached)",
                    (false, false) => "pending (locked)",
                };

                let rev_suffix = entry
                    .resolved_rev
                    .as_deref()
                    .map(|r| format!(" rev:{}", &r[..r.len().min(7)]))
                    .unwrap_or_default();

                (
                    status,
                    format!("sha256:{}{}", entry.short_sha256(), rev_suffix),
                )
            }
            (Some(_), Some(_)) => ("outdated", "run `ob sync`".to_string()),
            (Some(_), None) => ("pending", "unlocked".to_string()),
            (None, _) => ("invalid spec", "check ob.toml".to_string()),
        };

        if json {
            rows.push(serde_json::json!({
                "alias": alias, "spec": raw_spec, "status": status, "detail": hash_info
            }));
            continue;
        }
        let status_painted = match status {
            "synced" => st.green(status),
            "cached" | "local (uncached)" => st.cyan(status),
            "outdated" | "pending" | "pending (locked)" => st.yellow(status),
            _ => st.red(status),
        };
        println!(
            "{} {} {} [{status_painted}] {}",
            st.dim(branch),
            st.bold(alias),
            st.dim(format!("({raw_spec})")),
            st.dim(hash_info)
        );
    }
    if json {
        println!(
            "{}",
            serde_json::json!({
                "name": manifest.package.name,
                "version": manifest.package.version,
                "dependencies": rows,
            })
        );
    }
}

fn build_shell_command(script_cmd: &str, extra_args: &[String]) -> String {
    if extra_args.is_empty() {
        return script_cmd.to_string();
    }

    let quoted: Vec<String> = extra_args.iter().map(|arg| shell_escape(arg)).collect();
    format!("{script_cmd} {}", quoted.join(" "))
}

#[cfg(unix)]
fn shell_escape(arg: &str) -> String {
    if arg.is_empty() {
        return "''".to_string();
    }
    if arg.bytes().all(|b| {
        b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/' | b':' | b'=' | b'@')
    }) {
        return arg.to_string();
    }
    format!("'{}'", arg.replace('\'', "'\\''"))
}

#[cfg(windows)]
fn shell_escape(arg: &str) -> String {
    windows_cmd_escape(arg)
}

/// Escape one argument for `cmd /C`. Control characters (`\r`, `\n`, `\0`) are stripped/rejected
/// before reaching here. Inside double quotes `cmd.exe` does not process `^` escapes, so we avoid
/// caret-escaping inside quotes and double preceding backslashes before `"`.
#[cfg_attr(not(windows), allow(dead_code))]
fn windows_cmd_escape(arg: &str) -> String {
    if arg.is_empty() {
        return "\"\"".to_string();
    }
    let clean: String = arg
        .chars()
        .filter(|c| !matches!(c, '\r' | '\n' | '\0'))
        .collect();
    let needs_quotes = clean.contains([' ', '\t', '"']);
    let mut out = String::with_capacity(clean.len() + 4);
    if needs_quotes {
        out.push('"');
        let mut backslashes = 0usize;
        for c in clean.chars() {
            match c {
                '\\' => backslashes += 1,
                '"' => {
                    for _ in 0..(backslashes * 2 + 1) {
                        out.push('\\');
                    }
                    out.push('"');
                    backslashes = 0;
                }
                '%' => {
                    for _ in 0..backslashes {
                        out.push('\\');
                    }
                    backslashes = 0;
                    // Close quote, caret-escape %, reopen quote to stop %VAR% expansion.
                    out.push_str("\"^%\"");
                }
                _ => {
                    for _ in 0..backslashes {
                        out.push('\\');
                    }
                    backslashes = 0;
                    out.push(c);
                }
            }
        }
        for _ in 0..(backslashes * 2) {
            out.push('\\');
        }
        out.push('"');
    } else {
        for c in clean.chars() {
            match c {
                '&' | '|' | '<' | '>' | '^' | '%' | '!' | '(' | ')' => {
                    out.push('^');
                    out.push(c);
                }
                _ => out.push(c),
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn unix_escape_neutralises_shell_metacharacters() {
        assert_eq!(shell_escape("a; rm -rf /"), "'a; rm -rf /'");
        assert_eq!(shell_escape("it's"), "'it'\\''s'");
        assert_eq!(shell_escape("$(id)"), "'$(id)'");
    }

    #[test]
    fn windows_escape_neutralises_cmd_metacharacters() {
        for c in ['&', '|', '<', '>', '^', '%', '!'] {
            let out = windows_cmd_escape(&format!("a{c}b"));
            assert_eq!(out, format!("a^{c}b"));
        }
        assert_eq!(windows_cmd_escape("a b"), "\"a b\"");
        assert_eq!(windows_cmd_escape(""), "\"\"");
    }
}
