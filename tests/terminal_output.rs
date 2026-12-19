//! The terminal output of `ob`: no escape codes in a pipe, colors when asked for, `--color` beats the
//! environment, and `--json` is never painted.

use std::path::{Path, PathBuf};
use std::process::Command;

fn project(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ob-term-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_ob"))
        .args(["init", "--api"])
        .current_dir(&dir)
        .env_remove("NO_COLOR")
        .output()
        .unwrap();
    assert!(out.status.success());
    dir
}

/// stdout and stderr together, with the given environment on top of a clean one.
fn ob(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> String {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ob"));
    cmd.args(args)
        .current_dir(dir)
        .env_remove("NO_COLOR")
        .env_remove("FORCE_COLOR")
        .env_remove("CLICOLOR_FORCE")
        .env_remove("CLICOLOR")
        .env("CI", "1");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

const ESC: char = '\u{1b}';

#[test]
fn a_pipe_never_gets_escape_codes() {
    let dir = project("pipe");
    let commands: &[&[&str]] = &[
        &["--help"],
        &["test", "--help"],
        &["doctor"],
        &["lint"],
        &["routes"],
        &["tasks"],
        &["tree"],
        &["self", "list"],
        &["db", "status"],
        &["generate", "model", "Post", "title:string"],
        &["bogus-command"],
    ];
    for args in commands {
        let out = ob(&dir, args, &[]);
        assert!(!out.contains(ESC), "ob {args:?} painted a pipe:\n{out:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn color_always_paints_the_help_the_tables_and_the_summaries() {
    let dir = project("always");
    for args in [
        vec!["--color", "always", "--help"],
        vec!["--color=always", "test", "--help"],
        vec!["--color", "always", "routes"],
        vec!["--color", "always", "lint"],
        vec!["--color", "always", "tree"],
        vec!["--color", "always", "self", "list"],
        vec!["--color", "always", "bogus-command"],
    ] {
        let out = ob(&dir, &args, &[]);
        assert!(out.contains(ESC), "ob {args:?} was not painted:\n{out:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_color_flag_beats_the_environment() {
    let dir = project("flag");
    let never = ob(&dir, &["--color", "never", "lint"], &[("FORCE_COLOR", "1")]);
    assert!(!never.contains(ESC), "{never:?}");
    let always = ob(&dir, &["--color", "always", "lint"], &[("NO_COLOR", "1")]);
    assert!(always.contains(ESC), "{always:?}");
    // The environment alone still works.
    let forced = ob(&dir, &["lint"], &[("FORCE_COLOR", "1")]);
    assert!(forced.contains(ESC), "{forced:?}");
    let off = ob(&dir, &["lint"], &[("NO_COLOR", "1"), ("FORCE_COLOR", "1")]);
    assert!(!off.contains(ESC), "{off:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn json_is_one_document_and_never_painted() {
    let dir = project("json");
    for args in [
        vec!["--color", "always", "lint", "--json"],
        vec!["--color", "always", "routes", "--json"],
        vec!["--color", "always", "tree", "--json"],
        vec!["--color", "always", "self", "list", "--json"],
    ] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_ob"));
        let out = cmd.args(&args).current_dir(&dir).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        assert!(!text.contains(ESC), "ob {args:?}: {text:?}");
        serde_json::from_str::<serde_json::Value>(&text)
            .unwrap_or_else(|e| panic!("ob {args:?} is not one JSON document ({e}): {text}"));
    }
    let _ = std::fs::remove_dir_all(&dir);
}
