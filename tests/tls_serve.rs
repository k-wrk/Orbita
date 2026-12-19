//! Native TLS (OPS-02): a real handshake with a self-signed certificate, HTTP/1.1 and HTTP/2, and a server that
//! refuses to start unencrypted when the TLS setting is incomplete. Needs `openssl` and `curl`; skipped without them.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn have(tool: &str, arg: &str) -> bool {
    Command::new(tool)
        .arg(arg)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn tools() -> bool {
    have("openssl", "version") && have("curl", "--version")
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ob-tls-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn self_signed(dir: &Path) {
    let run = |args: &[&str]| {
        let ok = Command::new("openssl")
            .args(args)
            .current_dir(dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success();
        assert!(ok, "openssl {args:?} failed");
    };
    // A key with a named curve: some OpenSSL versions write explicit curve parameters with `req -newkey ec`,
    // which rustls does not accept.
    run(&[
        "ecparam",
        "-name",
        "prime256v1",
        "-genkey",
        "-noout",
        "-out",
        "key.pem",
    ]);
    std::fs::write(
        dir.join("openssl.cnf"),
        "[req]\ndistinguished_name = dn\nx509_extensions = ext\nprompt = no\n[dn]\nCN = localhost\n[ext]\nsubjectAltName = DNS:localhost,IP:127.0.0.1\n",
    )
    .unwrap();
    run(&[
        "req",
        "-new",
        "-x509",
        "-key",
        "key.pem",
        "-out",
        "cert.pem",
        "-days",
        "2",
        "-config",
        "openssl.cnf",
    ]);
}

fn app(dir: &Path, port: u16, serve_tls: &str) {
    std::fs::write(
        dir.join("app.tyl"),
        format!(
            r#"local http = require("ob:http")
local router = require("ob:router")
local app = router.new():get("/", function(ctx) return ctx:text("secure") end)
http.serve({{ host = "127.0.0.1", port = {port}{serve_tls} }}, app:handler())
"#
        ),
    )
    .unwrap();
}

fn spawn(dir: &Path) -> std::process::Child {
    Command::new(env!("CARGO_BIN_EXE_ob"))
        .args(["run", "app.tyl", "-A"])
        .current_dir(dir)
        .env("ORBITA_ACCESS_LOG", "off")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

fn wait_up(child: &mut std::process::Child, port: u16) {
    let end = Instant::now() + Duration::from_secs(30);
    while Instant::now() < end {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return;
        }
        if let Ok(Some(status)) = child.try_wait() {
            let mut err = String::new();
            if let Some(mut e) = child.stderr.take() {
                let _ = std::io::Read::read_to_string(&mut e, &mut err);
            }
            panic!("the server exited ({status}): {err}");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("the server did not start");
}

fn curl(dir: &Path, port: u16, flag: &str) -> String {
    let out = Command::new("curl")
        .args(["-sS", "--max-time", "10", "--cacert", "cert.pem", flag])
        .args(["-o", "-", "-w", " %{http_version}"])
        .arg(format!("https://localhost:{port}/"))
        .args(["--resolve", &format!("localhost:{port}:127.0.0.1")])
        .current_dir(dir)
        .output()
        .unwrap();
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

#[test]
fn a_self_signed_certificate_serves_http1_and_http2() {
    if !tools() {
        eprintln!("skipped: openssl and curl are needed");
        return;
    }
    let dir = scratch("serve");
    self_signed(&dir);
    let port = free_port();
    app(
        &dir,
        port,
        r#", tls = { cert = "cert.pem", key = "key.pem" }"#,
    );
    let mut child = spawn(&dir);
    wait_up(&mut child, port);
    let h1 = curl(&dir, port, "--http1.1");
    let h2 = curl(&dir, port, "--http2");
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(h1.trim(), "secure 1.1", "{h1}");
    assert_eq!(h2.trim(), "secure 2", "{h2}");
}

#[test]
fn an_incomplete_tls_setting_stops_the_server_instead_of_serving_plain_http() {
    let dir = scratch("closed");
    let port = free_port();
    let cases = [
        (r#", tls = { cert = "cert.pem" }"#, "both `cert` and `key`"),
        (
            r#", tls = { certificate = "a", key = "b" }"#,
            "unknown field 'certificate'",
        ),
        (", tls = false", "`tls` must be a table"),
    ];
    for (serve_tls, expected) in cases {
        app(&dir, port, serve_tls);
        let out = Command::new(env!("CARGO_BIN_EXE_ob"))
            .args(["run", "app.tyl", "-A"])
            .current_dir(&dir)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
            .wait_with_output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr).to_string();
        assert!(!out.status.success(), "{serve_tls} started anyway: {err}");
        assert!(err.contains(expected), "{serve_tls}: {err}");
    }
    // The same through `[server]` in the config: a certificate without a key.
    app(&dir, port, "");
    std::fs::write(
        dir.join("config.toml"),
        "[server]\ntls_cert = \"cert.pem\"\n",
    )
    .unwrap();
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
    assert!(
        err.contains("tls_cert and tls_key must be set together"),
        "{err}"
    );
}

#[test]
fn doctor_flags_an_expired_certificate_and_a_key_that_does_not_match() {
    let dir = scratch("doctor");
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tls");
    let run = |cert: &str, key: &str| {
        std::fs::write(
            dir.join("config.toml"),
            format!("[server]\ntls_cert = \"{cert}\"\ntls_key = \"{key}\"\n"),
        )
        .unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_ob"))
            .arg("doctor")
            .current_dir(&dir)
            .output()
            .unwrap();
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    };
    for f in ["expired-cert.pem", "expired-key.pem", "other-key.pem"] {
        std::fs::copy(fixtures.join(f), dir.join(f)).unwrap();
    }
    let expired = run("expired-cert.pem", "expired-key.pem");
    let mismatch = run("expired-cert.pem", "other-key.pem");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(expired.contains("has expired"), "{expired}");
    assert!(!mismatch.contains("the key matches"), "{mismatch}");
    assert!(
        mismatch.to_lowercase().contains("fail") || mismatch.contains("[x]"),
        "{mismatch}"
    );
}
