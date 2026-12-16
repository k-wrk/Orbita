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
