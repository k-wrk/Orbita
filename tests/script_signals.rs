//! `kill <pid of ob run <script>>` has to reach the script. It used to end `ob` and leave the script's own
//! process running (a server holding its port).

#![cfg(unix)]

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[test]
fn sigterm_on_a_script_runner_reaches_the_script() {
    let dir = std::env::temp_dir().join(format!("ob-sigterm-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let marker = dir.join("got-term");
    // The script traps SIGTERM, writes a marker file and exits; without forwarding it would sleep on.
    std::fs::write(
        dir.join("ob.toml"),
        "[package]\nname = \"sig\"\nversion = \"0.1.0\"\nentry = \"main.tyl\"\n\n[scripts]\nwait = \"trap 'echo x > got-term; exit 0' TERM; echo ready > ready; while true; do sleep 0.1; done\"\n",
    )
    .unwrap();
    std::fs::write(dir.join("main.tyl"), "print('x')\n").unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_ob"))
        .args(["run", "wait"])
        .current_dir(&dir)
        .env("NO_COLOR", "1")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    let start = Instant::now();
    while !dir.join("ready").exists() {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "script never started"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let status = Command::new("kill")
        .arg(child.id().to_string())
        .status()
        .unwrap();
    assert!(status.success());

    let start = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if start.elapsed() > Duration::from_secs(20) {
            let _ = child.kill();
            panic!("ob did not end after the script received SIGTERM");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(marker.exists(), "the script never received SIGTERM");
    let _ = std::fs::remove_dir_all(&dir);
}
