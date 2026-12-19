//! `ob:broadcast` over a real WebSocket: a client that subscribes receives what a route publishes, while its handler is
//! waiting for the next message. This failed with "error borrowing userdata": the task that forwards a broadcast could not
//! `send` on a socket that `recv` was holding.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Server {
    dir: std::path::PathBuf,
    port: u16,
    child: Child,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn start() -> Server {
    start_workers(1)
}

fn start_workers(workers: usize) -> Server {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let dir = std::env::temp_dir().join(format!("ob-realtime-ws-{}-{workers}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("app.tyl"),
        format!(
            r#"local http = require("ob:http")
local router = require("ob:router")
local broadcast = require("ob:broadcast")
local app = router.new():post("/publish", function(ctx)
    return ctx:text(tostring(broadcast.to("public:t", "news", {{ n = 7 }})))
end)
http.serve({{ host = "127.0.0.1", port = {port}, workers = {workers}, ws = broadcast.ws_handler() }}, app:handler())
"#
        ),
    )
    .unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_ob"))
        .args(["run", "app.tyl", "-A"])
        .current_dir(&dir)
        .env("NO_COLOR", "1")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let server = Server { dir, port, child };
    let end = Instant::now() + Duration::from_secs(30);
    while Instant::now() < end {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return server;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("the server did not start");
}

fn ws_connect(port: u16) -> TcpStream {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    s.write_all(
        ("GET /ws HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n").as_bytes(),
    )
    .unwrap();
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        s.read_exact(&mut byte).unwrap();
        head.push(byte[0]);
    }
    assert!(String::from_utf8_lossy(&head).contains("101"), "no upgrade");
    s
}

/// One masked text frame from the client.
fn ws_send(s: &mut TcpStream, text: &str) {
    let mask = [1u8, 2, 3, 4];
    let mut frame = vec![0x81, 0x80 | text.len() as u8];
    frame.extend_from_slice(&mask);
    frame.extend(text.bytes().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    s.write_all(&frame).unwrap();
}

/// The next text frame from the server (short ones, which is all this test sends).
fn ws_recv(s: &mut TcpStream) -> String {
    let mut head = [0u8; 2];
    s.read_exact(&mut head).unwrap();
    let mut body = vec![0u8; (head[1] & 0x7f) as usize];
    s.read_exact(&mut body).unwrap();
    String::from_utf8(body).unwrap()
}

fn publish(port: u16) -> String {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.write_all(
        b"POST /publish HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    )
    .unwrap();
    let mut reply = String::new();
    s.read_to_string(&mut reply).unwrap();
    reply.rsplit("\r\n\r\n").next().unwrap_or("").to_string()
}

#[test]
fn a_subscriber_receives_what_a_route_publishes() {
    let server = start();
    let mut client = ws_connect(server.port);
    ws_send(
        &mut client,
        r#"{"action":"subscribe","channel":"public:t"}"#,
    );
    assert!(ws_recv(&mut client).contains("subscribed"));
    assert_eq!(publish(server.port), "1", "one subscriber");
    let message = ws_recv(&mut client);
    assert!(
        message.contains(r#""event":"news""#) && message.contains(r#""n":7"#),
        "got {message}"
    );
    // the subscription survives: a second publish arrives too
    assert_eq!(publish(server.port), "1");
    assert!(ws_recv(&mut client).contains("news"));
}

/// With two workers the subscribers are spread over both, and a message published through one connection must reach all
/// of them. Without the relay only the ones that share the publisher's worker got it (a quarter to a third with four
/// workers). On a system that hands every connection to one worker (macOS) this cannot tell the difference; Linux can.
#[cfg(unix)]
#[test]
fn with_several_workers_every_subscriber_gets_what_is_published() {
    let server = start_workers(2);
    let mut clients: Vec<TcpStream> = (0..16).map(|_| ws_connect(server.port)).collect();
    for c in &mut clients {
        ws_send(c, r#"{"action":"subscribe","channel":"public:t"}"#);
        assert!(ws_recv(c).contains("subscribed"));
    }
    // The relay connects when a worker first uses the hub, which is the first subscription.
    std::thread::sleep(Duration::from_millis(500));
    publish(server.port);
    for (i, c) in clients.iter_mut().enumerate() {
        let message = ws_recv(c);
        assert!(
            message.contains(r#""event":"news""#),
            "subscriber {i} of 16 got {message}"
        );
    }
}
