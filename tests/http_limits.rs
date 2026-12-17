//! `max_requests` does not make the server take one connection at a time, and `ctx.query` is decoded.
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

fn project(name: &str, serve_opts: &str) -> (std::path::PathBuf, u16) {
    let dir = std::env::temp_dir().join(format!("ob-limits-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let port = free_port();
    std::fs::write(
        dir.join("app.tyl"),
        format!(
            r#"local http = require("ob:http")
local router = require("ob:router")
local app = router.new():get("/q", function(ctx)
    return ctx:text(tostring(ctx.query.q) .. "|" .. tostring(ctx.query["a b"]))
end)
http.serve({{ host = "127.0.0.1", port = {port}{serve_opts} }}, app:handler())
"#
        ),
    )
    .unwrap();
    (dir, port)
}

fn run(dir: &std::path::Path) -> std::process::Child {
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

fn get(stream: &mut std::net::TcpStream, path: &str, close: bool) -> String {
    let conn = if close { "close" } else { "keep-alive" };
    stream
        .write_all(
            format!("GET {path} HTTP/1.1\r\nHost: x\r\nConnection: {conn}\r\n\r\n").as_bytes(),
        )
        .unwrap();
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let n = stream.read(&mut chunk).unwrap_or(0);
        buf.extend_from_slice(&chunk[..n]);
        let text = String::from_utf8_lossy(&buf).to_string();
        if let Some(i) = text.find("\r\n\r\n") {
            let len = text[..i]
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                })
                .unwrap_or(0);
            if text.len() >= i + 4 + len {
                return text[i + 4..i + 4 + len].to_string();
            }
        }
        if n == 0 || Instant::now() > end {
            return text;
        }
    }
}

#[test]
fn the_query_arrives_decoded() {
    let (dir, port) = project("query", "");
    let mut server = run(&dir);
    wait_up(port);
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    assert_eq!(
        get(&mut s, "/q?q=a%20b%26c+d&a%20b=%C3%A1", true),
        "a b&c d|á"
    );
    let _ = server.kill();
    let _ = server.wait();
}

#[test]
fn an_open_connection_does_not_hold_up_the_others_when_max_requests_is_set() {
    let (dir, port) = project("max", ", max_requests = 6");
    let mut server = run(&dir);
    wait_up(port);
    // A keep-alive connection that stays open after its request...
    let mut held = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    held.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    assert_eq!(get(&mut held, "/q?q=1", false), "1|nil");
    // ...must not stop another connection from being served.
    for i in 2..=6 {
        let mut other = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        other
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        assert_eq!(
            get(&mut other, &format!("/q?q={i}"), true),
            format!("{i}|nil")
        );
    }
    // After the sixth request the server stops on its own.
    let end = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(status) = server.try_wait().unwrap() {
            assert!(status.success(), "{status:?}");
            break;
        }
        assert!(
            Instant::now() < end,
            "the server did not stop after max_requests"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn access_lines_reach_a_redirected_stdout_within_a_moment_and_at_shutdown() {
    let (dir, port) = project("accesslog", "");
    let out = dir.join("out.log");
    let mut server = Command::new(env!("CARGO_BIN_EXE_ob"))
        .args(["run", "app.tyl", "-A"])
        .current_dir(&dir)
        .env("ORBITA_ACCESS_LOG", "on")
        .env("NO_COLOR", "1")
        .stdout(std::fs::File::create(&out).unwrap())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_up(port);
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    assert_eq!(get(&mut s, "/q?q=1", true), "1|nil");
    // The buffer is emptied every 50 ms: the line is in the file well within a second.
    let end = Instant::now() + Duration::from_secs(3);
    while !std::fs::read_to_string(&out)
        .unwrap_or_default()
        .contains("/q")
    {
        assert!(Instant::now() < end, "no access line after 3 s");
        std::thread::sleep(Duration::from_millis(50));
    }
    // A request right before a stop is not lost.
    let mut s2 = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s2.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    assert_eq!(get(&mut s2, "/q?q=last", true), "last|nil");
    Command::new("kill")
        .args(["-TERM", &server.id().to_string()])
        .status()
        .unwrap();
    let _ = server.wait();
    let log = std::fs::read_to_string(&out).unwrap();
    assert!(log.matches("/q").count() >= 2, "{log}");
}
