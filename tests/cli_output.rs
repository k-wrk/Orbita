//! Terminal output: a pipe or `NO_COLOR` never gets escape codes, and the columns are the same.

use std::path::PathBuf;
use std::process::Command;

fn project(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ob-cli-output-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let ok = Command::new(env!("CARGO_BIN_EXE_ob"))
        .args(["init", "--web", "--no-agent"])
        .current_dir(&dir)
        .output()
        .unwrap()
        .status
        .success();
    assert!(ok);
    dir
}

#[test]
fn piped_output_has_no_escape_codes() {
    let dir = project("pipe");
    for args in [
        vec!["doctor"],
        vec!["lint"],
        vec!["test"],
        vec!["db", "status"],
        vec!["routes"],
        vec!["--help"],
        vec!["run", "--help"],
        vec!["test", "-h"],
    ] {
        for color_env in [None::<(&str, &str)>, Some(("NO_COLOR", "1"))] {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_ob"));
            cmd.args(&args)
                .current_dir(&dir)
                .env("TERM", "xterm-256color");
            if let Some((k, v)) = color_env {
                cmd.env(k, v);
            }
            let out = cmd.output().unwrap();
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            assert!(
                !text.contains('\x1b'),
                "{args:?} printed escape codes ({color_env:?}):
{text}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn doctor_columns_line_up() {
    let dir = project("cols");
    let out = Command::new(env!("CARGO_BIN_EXE_ob"))
        .arg("doctor")
        .current_dir(&dir)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    // Every check line has its message at the same column.
    let cols: std::collections::HashSet<usize> = text
        .lines()
        .filter(|l| l.starts_with('['))
        .map(|l| {
            let after_mark = &l[7..];
            let name_end = after_mark.find("  ").unwrap();
            let rest = &after_mark[name_end..];
            7 + name_end + (rest.len() - rest.trim_start().len())
        })
        .collect();
    assert_eq!(
        cols.len(),
        1,
        "messages start at different columns:\n{text}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// `ob docs | head` closes stdout before the command writes: it must end quietly, not with a panic.
#[cfg(unix)]
#[test]
fn a_closed_pipe_ends_quietly_without_a_panic() {
    use std::process::Stdio;
    let mut child = Command::new(env!("CARGO_BIN_EXE_ob"))
        .arg("docs")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn ob");
    drop(child.stdout.take()); // nobody reads: the first write fails
    let out = child.wait_with_output().expect("wait");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!err.contains("panicked"), "no panic message: {err}");
    assert_eq!(
        out.status.code(),
        Some(141),
        "the status of a process killed by SIGPIPE"
    );
}

/// Removes the escape sequences (`ESC [ ... letter`) from a text.
fn strip_ansi(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            for n in chars.by_ref() {
                if n.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// A run time (`in 43ms`) differs between two runs; the rest of the line must not.
fn without_timing(text: &str) -> String {
    text.lines()
        .map(|l| match l.find(" file(s) in ") {
            Some(i) => &l[..i],
            None => l,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Colour is paint only: with colour forced on a command prints the same words in the same columns as
/// in a pipe, and it does print escape codes (so the colour is really there).
#[test]
fn colour_changes_nothing_but_the_paint() {
    let dir = project("paint");
    let run = |args: &[&str], force: bool| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_ob"));
        cmd.args(args)
            .current_dir(&dir)
            .env("TERM", "xterm-256color");
        if force {
            cmd.env("CLICOLOR_FORCE", "1");
        }
        let out = cmd.output().unwrap();
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    };
    for args in [
        vec!["test"],
        vec!["db", "status"],
        vec!["doctor"],
        vec!["lint"],
        vec!["--help"],
        vec!["test", "-h"],
    ] {
        let plain = run(&args, false);
        let coloured = run(&args, true);
        assert!(!plain.contains('\x1b'), "{args:?} plain has escapes");
        if args != ["lint"] && args != ["db", "status"] {
            assert!(
                coloured.contains('\x1b'),
                "{args:?} has no colour when forced:\n{coloured}"
            );
        }
        assert_eq!(
            without_timing(&strip_ansi(&coloured)),
            without_timing(&plain),
            "{args:?}: colour changed the words"
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}
