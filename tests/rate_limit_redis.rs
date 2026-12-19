//! OPS-01: two server processes share one rate limit through Redis (needs `ORBITA_TEST_REDIS_URL`; CI has one),
//! and an invalid `redis_url` is an error at registration, not a limit that silently switches off.
#![cfg(unix)]

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn project(name: &str, port: u16, redis_url: &str, prefix: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("ob-rlr-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("app.tyl"),
        format!(
            r#"local http = require("ob:http")
local router = require("ob:router")
local app = router.new()
    :use(router.rate_limit({{ store = "redis", redis_url = "{redis_url}", prefix = "{prefix}", max = 3, window = 60, on_error = "deny" }}))
    :get("/", function(ctx) return ctx:text("ok") end)
http.serve({{ host = "127.0.0.1", port = {port} }}, app:handler())
"#
        ),
    )
    .unwrap();
    dir
}

fn spawn(dir: &std::path::Path) -> std::process::Child {
    Command::new(env!("CARGO_BIN_EXE_ob"))
        .args(["run", "app.tyl", "-A"])
        .current_dir(dir)
        .env("ORBITA_ACCESS_LOG", "off")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

fn wait_up(port: u16) {
    let end = Instant::now() + Duration::from_secs(30);
    while Instant::now() < end {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("the server did not start");
}

fn status(port: u16) -> u16 {
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s.write_all(b"GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
        .unwrap();
    let mut buf = String::new();
    let _ = s.read_to_string(&mut buf);
    buf.split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0)
}

#[test]
fn two_processes_share_one_limit_through_redis() {
    let Ok(url) = std::env::var("ORBITA_TEST_REDIS_URL") else {
        eprintln!("skipped: ORBITA_TEST_REDIS_URL is not set");
        return;
    };
    let prefix = format!("ob-test:{}:", std::process::id());
    let (pa, pb) = (free_port(), free_port());
    let (da, db) = (
        project("a", pa, &url, &prefix),
        project("b", pb, &url, &prefix),
    );
    let (mut a, mut b) = (spawn(&da), spawn(&db));
    wait_up(pa);
    wait_up(pb);
    // Alternate between the two processes: the fourth request is refused wherever it lands.
    let got: Vec<u16> = [pa, pb, pa, pb, pa, pb]
        .iter()
        .map(|p| status(*p))
        .collect();
    let _ = a.kill();
    let _ = b.kill();
    let _ = a.wait();
    let _ = b.wait();
    let _ = std::fs::remove_dir_all(&da);
    let _ = std::fs::remove_dir_all(&db);
    assert_eq!(got, vec![200, 200, 200, 429, 429, 429]);
}

#[test]
fn an_invalid_redis_url_stops_the_server() {
    let port = free_port();
    let dir = project("badurl", port, "not a url", "x:");
    let out = Command::new(env!("CARGO_BIN_EXE_ob"))
        .args(["run", "app.tyl", "-A"])
        .current_dir(&dir)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr).to_string();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!out.status.success(), "{err}");
    assert!(err.contains("invalid redis_url"), "{err}");
}
