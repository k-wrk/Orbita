//! A Redis that accepts the connection and never answers must end in an error, not hold the caller
//! for ever (the client library waits for its handshake with no time limit).
#![cfg(unix)]

use std::process::Command;
use std::time::{Duration, Instant};

#[test]
fn the_cache_gives_up_on_a_redis_that_never_answers() {
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = silent.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        while let Ok((c, _)) = silent.accept() {
            held.push(c);
            if held.len() > 20 {
                break;
            }
        }
    });
    let dir = std::env::temp_dir().join(format!("ob-redis-silent-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("app.tyl"),
        format!(
            "local cache = require(\"ob:cache\")\n\
             local ok, err = pcall(cache.use, \"redis\", {{ url = \"redis://127.0.0.1:{port}/\" }})\n\
             print(\"connected=\" .. tostring(ok))\n\
             print(tostring(err))\n"
        ),
    )
    .unwrap();
    let started = Instant::now();
    let out = Command::new(env!("CARGO_BIN_EXE_ob"))
        .args(["run", "app.tyl", "-A"])
        .current_dir(&dir)
        .env("NO_COLOR", "1")
        .output()
        .unwrap();
    let took = started.elapsed();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(text.contains("connected=false"), "{text}");
    assert!(text.contains("redis"), "{text}");
    assert!(took < Duration::from_secs(20), "took {took:?}: {text}");
}
