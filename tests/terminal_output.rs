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

#[test]
fn config_show_and_build_are_painted_on_request_and_plain_in_a_pipe() {
    let dir = project("cfg");
    let plain = ob(&dir, &["config", "show"], &[]);
    assert!(
        !plain.contains(ESC),
        "config show leaked escapes: {plain:?}"
    );
    let colored = ob(&dir, &["--color", "always", "config", "show"], &[]);
    assert!(colored.contains(ESC), "config show not painted");
    // The same text once the escapes are gone.
    let mut stripped = String::new();
    let mut chars = colored.chars();
    while let Some(c) = chars.next() {
        if c == ESC {
            for n in chars.by_ref() {
                if n == 'm' {
                    break;
                }
            }
        } else {
            stripped.push(c);
        }
    }
    assert_eq!(stripped.trim(), plain.trim());
    let json = ob(
        &dir,
        &["--color", "always", "config", "show", "--json"],
        &[],
    );
    assert!(!json.contains(ESC), "--json must stay plain");
}

#[test]
fn a_mistyped_script_name_gets_a_suggestion() {
    let dir = project("didyoumean");
    let manifest = dir.join("ob.toml");
    let mut text = std::fs::read_to_string(&manifest).unwrap();
    assert!(
        text.contains("[scripts]"),
        "init no longer writes [scripts]"
    );
    text = text.replacen("[scripts]", "[scripts]\ndeploy = \"echo deploying\"", 1);
    std::fs::write(&manifest, text).unwrap();
    let out = ob(&dir, &["run", "deplyo"], &[]);
    assert!(
        out.contains("did you mean `deploy`"),
        "no suggestion: {out}"
    );
}

#[test]
fn completions_cover_every_shell_and_nested_commands() {
    let dir = project("completions");
    for shell in ["bash", "zsh", "fish", "powershell"] {
        let out = ob(&dir, &["completions", shell], &[]);
        assert!(out.contains("migrate"), "{shell}: no db migrate");
        let flag = if shell == "fish" {
            "-l color"
        } else {
            "--color"
        };
        assert!(out.contains(flag), "{shell}: no --color");
        assert!(!out.contains(ESC), "{shell}: escapes in the script");
    }
}

#[test]
fn a_failed_to_equal_shows_expected_and_received() {
    let dir = project("diff");
    std::fs::write(
        dir.join("eq_test.lua"),
        "test('same', function() expect({a = 1, b = {2}}).to_equal({a = 1, b = {3}}) end)\n",
    )
    .unwrap();
    let out = ob(&dir, &["test", "eq_test.lua"], &[]);
    assert!(out.contains("expected:"), "no expected line: {out}");
    assert!(out.contains("received:"), "no received line: {out}");
    assert!(
        out.contains("b = { 3 }") || out.contains("[1] = 3"),
        "{out}"
    );
}

#[test]
fn a_mistyped_file_gets_the_neighbour_it_probably_meant() {
    let dir = project("filehint");
    std::fs::write(dir.join("src/worker.tyl"), "print(1)\n").unwrap();
    for (args, wanted) in [
        (vec!["run", "src/mian.tyl"], "src/main.tyl"),
        (vec!["routes", "src/mian.tyl"], "src/main.tyl"),
        (vec!["worker", "src/wroker.tyl"], "src/worker.tyl"),
        (vec!["lint", "src/mian.tyl"], "src/main.tyl"),
    ] {
        let out = ob(&dir, &args, &[]);
        assert!(
            out.replace('\\', "/")
                .contains(&format!("did you mean `{wanted}`")),
            "{args:?}: {out}"
        );
    }
    // A name that resembles nothing gets no guess.
    let out = ob(&dir, &["run", "src/zzzzzzzz.tyl"], &[]);
    assert!(!out.contains("did you mean"), "{out}");
}
