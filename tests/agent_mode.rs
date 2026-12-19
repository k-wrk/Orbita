//! Agent mode (`ORBITA_AGENT=1` or `[agent] mode = true`): an audit log with one JSON line per command,
//! narrower permission defaults, and no change at all outside the mode.

use std::path::PathBuf;
use std::process::Command;

fn project(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ob-agentmode-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_ob"))
        .args(["init", "--no-agent"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    dir
}

fn ob(dir: &std::path::Path, args: &[&str], agent: bool) -> (bool, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ob"));
    cmd.args(args)
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .env_remove("ORBITA_AGENT");
    if agent {
        cmd.env("ORBITA_AGENT", "1");
    }
    let out = cmd.output().unwrap();
    (
        out.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

fn log_lines(dir: &std::path::Path) -> Vec<serde_json::Value> {
    let text = std::fs::read_to_string(dir.join("storage/logs/agent.log")).unwrap_or_default();
    text.lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[test]
fn a_command_in_agent_mode_leaves_one_log_line_and_no_secret() {
    let dir = project("log");
    let (_, text) = ob(
        &dir,
        &[
            "lint",
            "--token=hunter2",
            "postgres://user:hunter2@db.example/app",
            "KEY=hunter2",
        ],
        true,
    );
    let lines = log_lines(&dir);
    assert_eq!(lines.len(), 1, "{text}");
    let line = &lines[0];
    assert!(line["time"].as_str().unwrap().ends_with('Z'));
    assert!(line["command"].as_str().unwrap().starts_with("ob lint"));
    assert!(line["exit"].is_number() && line["duration_ms"].is_number());
    let raw = std::fs::read_to_string(dir.join("storage/logs/agent.log")).unwrap();
    assert!(!raw.contains("hunter2"), "a secret reached the log: {raw}");
    assert!(raw.contains("user:***@db.example"), "{raw}");
}

#[test]
fn the_log_only_grows_and_ob_agent_log_shows_the_newest_first() {
    let dir = project("grow");
    ob(&dir, &["lint"], true);
    ob(&dir, &["routes"], true);
    let (ok, text) = ob(&dir, &["agent", "log"], true);
    assert!(ok, "{text}");
    let routes = text.find("ob routes").expect(&text);
    let lint = text.find("ob lint").expect(&text);
    assert!(routes < lint, "newest first: {text}");
    let (ok, json) = ob(&dir, &["agent", "log", "--json"], true);
    assert!(ok, "{json}");
    let doc: serde_json::Value = serde_json::from_str(json.trim()).unwrap();
    assert_eq!(doc["ok"], true);
    assert_eq!(doc["items"][0]["command"], "ob agent log");
    assert_eq!(doc["items"].as_array().unwrap().len(), 3);
}

#[test]
fn outside_agent_mode_nothing_is_logged() {
    let dir = project("off");
    ob(&dir, &["lint"], false);
    assert!(!dir.join("storage/logs/agent.log").exists());
    let (ok, text) = ob(&dir, &["agent", "log"], false);
    assert!(ok, "{text}");
    assert!(text.contains("No agent commands"), "{text}");
}

#[test]
fn the_manifest_switches_the_mode_on() {
    let dir = project("manifest");
    let toml = std::fs::read_to_string(dir.join("ob.toml")).unwrap();
    std::fs::write(
        dir.join("ob.toml"),
        format!("{toml}\n[agent]\nmode = true\n"),
    )
    .unwrap();
    ob(&dir, &["lint"], false);
    assert_eq!(log_lines(&dir).len(), 1);
}

#[test]
fn permission_flags_are_refused_and_the_message_names_the_key_to_add() {
    let dir = project("flags");
    for flag in ["--allow-all", "-A", "--allow-net=example.com"] {
        let (ok, text) = ob(&dir, &["lint", flag], true);
        assert!(!ok, "{flag}: {text}");
        assert!(
            text.contains("[permissions]") && text.contains("ob.toml"),
            "{flag}: {text}"
        );
    }
    // Outside the mode the flag still means what it did.
    let (_, text) = ob(&dir, &["lint", "--allow-net=example.com"], false);
    assert!(!text.contains("agent mode"), "{text}");
}

#[test]
fn a_write_outside_the_project_is_withheld_in_agent_mode_only() {
    let dir = project("write");
    let outside = std::env::temp_dir().join(format!("ob-agentmode-out-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&outside);
    let toml = std::fs::read_to_string(dir.join("ob.toml")).unwrap();
    let toml = format!(
        "{toml}\n[permissions]\nwrite = [{:?}]\n",
        outside.display().to_string()
    );
    std::fs::write(dir.join("ob.toml"), toml).unwrap();
    let target = outside.join("x.txt");
    std::fs::write(
        dir.join("w.tyl"),
        format!(
            "local fs = require(\"ob:fs\")\nfs.write_file({:?}, \"x\")\n",
            target.display().to_string()
        ),
    )
    .unwrap();

    let (ok, text) = ob(&dir, &["run", "w.tyl"], true);
    assert!(
        !ok && text.contains("write") && text.contains("[permissions]"),
        "{text}"
    );
    assert!(!target.exists());

    let (ok, text) = ob(&dir, &["run", "w.tyl"], false);
    assert!(ok, "{text}");
    assert!(target.exists());
}
