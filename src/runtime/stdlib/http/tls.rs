//! Native TLS (rustls + HTTP/1.1 & HTTP/2 ALPN) (OPS-02). Certificates are managed outside Orbita.

use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as AutoServerBuilder;
use mlua::Value;
use tokio::net::TcpStream;
use tokio_rustls::TlsAcceptor;

/// Resolves the optional TLS acceptor from Lua `opts` or `[server]` config.
///
/// It never falls back to plain HTTP by accident: an incomplete or misspelled TLS setting is an error, because a
/// server that was meant to be encrypted must not start unencrypted without a word.
pub(super) fn resolve_server_tls(
    opts: &Value,
    server_cfg: &crate::config::ServerConfig,
    project_dir: &Path,
) -> mlua::Result<Option<TlsAcceptor>> {
    let err = |m: String| mlua::Error::RuntimeError(format!("http.serve tls: {m}"));
    let mut from_opts: Option<(String, String)> = None;
    if let Value::Table(tbl) = opts {
        match tbl.get::<Value>("tls")? {
            Value::Nil => {}
            Value::Table(t) => {
                for pair in t.pairs::<Value, Value>() {
                    let (k, _) = pair?;
                    let name = match &k {
                        Value::String(s) => s.to_string_lossy().to_string(),
                        _ => String::new(),
                    };
                    if name != "cert" && name != "key" {
                        return Err(err(format!(
                            "unknown field '{name}' (expected `cert` and `key`)"
                        )));
                    }
                }
                let cert = t.get::<String>("cert").unwrap_or_default();
                let key = t.get::<String>("key").unwrap_or_default();
                if cert.trim().is_empty() || key.trim().is_empty() {
                    return Err(err(
                        "both `cert` and `key` are required (paths to PEM files)".into(),
                    ));
                }
                from_opts = Some((cert, key));
            }
            _ => {
                return Err(err(
                    "`tls` must be a table: { cert = \"cert.pem\", key = \"key.pem\" }".into(),
                ));
            }
        }
    }
    let pair = match from_opts {
        Some(p) => Some(p),
        None => {
            let (c, k) = (server_cfg.tls_cert.trim(), server_cfg.tls_key.trim());
            match (c.is_empty(), k.is_empty()) {
                (true, true) => None,
                (false, false) => Some((c.to_string(), k.to_string())),
                _ => {
                    return Err(err(
                        "[server] tls_cert and tls_key must be set together".into()
                    ));
                }
            }
        }
    };
    let Some((cert_s, key_s)) = pair else {
        return Ok(None);
    };
    let resolve = |s: &str| {
        let p = PathBuf::from(s);
        if p.is_absolute() {
            p
        } else {
            project_dir.join(p)
        }
    };
    let (cert_p, key_p) = (resolve(&cert_s), resolve(&key_s));
    let info = inspect_tls_files(&cert_p, &key_p).map_err(|e| err(format!("{e:#}")))?;
    match info.expiry() {
        Expiry::Expired => eprintln!(
            "warning: the TLS certificate '{}' has expired; browsers will refuse it",
            cert_p.display()
        ),
        Expiry::Soon(days) => eprintln!(
            "warning: the TLS certificate '{}' expires in {days} day(s)",
            cert_p.display()
        ),
        Expiry::Fine => {}
    }
    Ok(Some(
        load_tls_acceptor(&cert_p, &key_p).map_err(|e| err(format!("{e:#}")))?,
    ))
}

/// Performs the TLS handshake and serves HTTP/1.1 + HTTP/2 over the TLS stream.
pub(super) async fn serve_tls_connection<S, B>(
    acceptor: TlsAcceptor,
    stream: TcpStream,
    service: S,
    watcher: hyper_util::server::graceful::Watcher,
) where
    S: hyper::service::Service<
            hyper::Request<hyper::body::Incoming>,
            Response = hyper::Response<B>,
            Error = std::convert::Infallible,
        > + Clone
        + Send
        + 'static,
    S::Future: Send + 'static,
    B: hyper::body::Body + Send + 'static,
    B::Data: Send,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    // A connection that never finishes the handshake must not hold a descriptor forever.
    let tls_stream =
        match tokio::time::timeout(Duration::from_secs(10), acceptor.accept(stream)).await {
            Ok(Ok(s)) => s,
            Ok(Err(e)) => {
                let msg = e.to_string();
                if msg.contains("InvalidContentType") || msg.contains("corrupt message") {
                    eprintln!(
                        "TLS handshake error: {msg} (a client spoke plain HTTP to the HTTPS port?)"
                    );
                } else {
                    eprintln!("TLS handshake error: {msg}");
                }
                return;
            }
            Err(_) => {
                eprintln!("TLS handshake error: timed out after 10s");
                return;
            }
        };
    let mut builder = AutoServerBuilder::new(TokioExecutor::new());
    builder
        .http1()
        .timer(hyper_util::rt::TokioTimer::new())
        .header_read_timeout(Duration::from_secs(15));
    builder.http2().max_concurrent_streams(100);
    let conn = builder
        .serve_connection_with_upgrades(TokioIo::new(tls_stream), service)
        .into_owned();
    if let Err(e) = watcher.watch(conn).await {
        let msg = e.to_string();
        if !msg.contains("connection closed before message completed") {
            eprintln!("HTTPS connection error: {msg}");
        }
    }
}

/// What `ob doctor` and the server know about a certificate and key pair.
#[derive(Debug)]
pub struct TlsInfo {
    pub certificates: usize,
    /// `notAfter` of the first certificate (the leaf), seconds since the Unix epoch, when it could be read.
    pub not_after: Option<i64>,
}

pub enum Expiry {
    Fine,
    Soon(i64),
    Expired,
}

impl TlsInfo {
    pub fn expiry(&self) -> Expiry {
        let Some(end) = self.not_after else {
            return Expiry::Fine;
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        if end < now {
            Expiry::Expired
        } else if end - now < 14 * 86_400 {
            Expiry::Soon((end - now) / 86_400)
        } else {
            Expiry::Fine
        }
    }
}

/// Parses the PEM files, checks that the key belongs to the certificate, and reads the expiry.
pub fn inspect_tls_files(cert_path: &Path, key_path: &Path) -> Result<TlsInfo> {
    let (certs, _key) = read_pem_pair(cert_path, key_path)?;
    // Building the server configuration is what rejects a key that does not match the certificate.
    load_tls_acceptor(cert_path, key_path)?;
    Ok(TlsInfo {
        certificates: certs.len(),
        not_after: certs.first().and_then(|c| not_after(c.as_ref())),
    })
}

/// Reads one DER element: (tag, content, rest).
fn der(buf: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let tag = *buf.first()?;
    let first = *buf.get(1)?;
    let (len, off) = if first < 0x80 {
        (first as usize, 2)
    } else {
        let n = (first & 0x7f) as usize;
        if n == 0 || n > 4 {
            return None;
        }
        let mut len = 0usize;
        for b in buf.get(2..2 + n)? {
            len = (len << 8) | *b as usize;
        }
        (len, 2 + n)
    };
    let content = buf.get(off..off + len)?;
    Some((tag, content, &buf[off + len..]))
}

/// `notAfter` of an X.509 certificate, without a parser dependency: Certificate > TBSCertificate > Validity.
fn not_after(cert: &[u8]) -> Option<i64> {
    let (_, cert_body, _) = der(cert)?;
    let (_, mut tbs, _) = der(cert_body)?;
    let (tag, _, rest) = der(tbs)?;
    if tag == 0xa0 {
        tbs = rest; // explicit version
    }
    let (_, _, rest) = der(tbs)?; // serial
    let (_, _, rest) = der(rest)?; // signature algorithm
    let (_, _, rest) = der(rest)?; // issuer
    let (_, validity, _) = der(rest)?;
    let (_, _, after_start) = der(validity)?;
    let (tag, text, _) = der(after_start)?;
    let t = std::str::from_utf8(text).ok()?;
    let (year, rest) = match tag {
        0x17 => {
            let yy: i64 = t.get(0..2)?.parse().ok()?;
            (if yy >= 50 { 1900 + yy } else { 2000 + yy }, t.get(2..)?)
        }
        0x18 => (t.get(0..4)?.parse().ok()?, t.get(4..)?),
        _ => return None,
    };
    let f = |i: usize| -> Option<i64> { rest.get(i..i + 2)?.parse().ok() };
    let (mo, d, h, mi, se) = (f(0)?, f(2)?, f(4)?, f(6)?, f(8).unwrap_or(0));
    // Days from civil (Howard Hinnant).
    let y = if mo <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if mo > 2 { mo - 3 } else { mo + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + h * 3600 + mi * 60 + se)
}

fn read_pem_pair(
    cert_path: &Path,
    key_path: &Path,
) -> Result<(
    Vec<rustls_pki_types::CertificateDer<'static>>,
    rustls_pki_types::PrivateKeyDer<'static>,
)> {
    let cert_file = File::open(cert_path)
        .with_context(|| format!("failed to open TLS certificate '{}'", cert_path.display()))?;
    let mut cert_reader = BufReader::new(cert_file);
    let certs: Vec<_> = rustls_pemfile::certs(&mut cert_reader)
        .collect::<std::result::Result<_, _>>()
        .with_context(|| {
            format!(
                "failed to parse PEM certificates in '{}'",
                cert_path.display()
            )
        })?;
    if certs.is_empty() {
        bail!("no PEM certificates found in '{}'", cert_path.display());
    }

    let key_file = File::open(key_path)
        .with_context(|| format!("failed to open TLS private key '{}'", key_path.display()))?;
    let mut key_reader = BufReader::new(key_file);
    let key = rustls_pemfile::private_key(&mut key_reader)
        .with_context(|| {
            format!(
                "failed to parse PEM private key in '{}'",
                key_path.display()
            )
        })?
        .ok_or_else(|| anyhow::anyhow!("no PEM private key found in '{}'", key_path.display()))?;

    Ok((certs, key))
}

/// Builds a `tokio_rustls::TlsAcceptor` with HTTP/2 and HTTP/1.1 ALPN support.
pub fn load_tls_acceptor(cert_path: &Path, key_path: &Path) -> Result<TlsAcceptor> {
    let (certs, key) = read_pem_pair(cert_path, key_path)?;
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut cfg = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .context("failed to configure TLS protocol versions")?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .context("failed to build TLS server configuration")?;
    cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(TlsAcceptor::from(Arc::new(cfg)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXPIRED: &str = include_str!("../../../../tests/fixtures/tls/expired-cert.pem");
    const EXPIRED_KEY: &str = include_str!("../../../../tests/fixtures/tls/expired-key.pem");

    const OTHER_KEY: &str = include_str!("../../../../tests/fixtures/tls/other-key.pem");

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("orbita-tls-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn inspect_rejects_missing_and_invalid_pem() {
        let dir = scratch("bad");
        let (c, k) = (dir.join("cert.pem"), dir.join("key.pem"));
        std::fs::write(&c, "not a pem").unwrap();
        std::fs::write(&k, "not a key").unwrap();
        assert!(inspect_tls_files(&c, &k).is_err());
        assert!(inspect_tls_files(&dir.join("missing.pem"), &k).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_expiry_of_a_certificate_is_read_from_its_validity() {
        let dir = scratch("expired");
        let (c, k) = (dir.join("cert.pem"), dir.join("key.pem"));
        std::fs::write(&c, EXPIRED).unwrap();
        std::fs::write(&k, EXPIRED_KEY).unwrap();
        let info = inspect_tls_files(&c, &k).unwrap();
        assert_eq!(info.certificates, 1);
        assert_eq!(info.not_after, Some(1_577_923_200)); // 2020-01-02T00:00:00Z
        assert!(matches!(info.expiry(), Expiry::Expired));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_key_that_does_not_belong_to_the_certificate_is_an_error() {
        let dir = scratch("mismatch");
        let (c, k) = (dir.join("cert.pem"), dir.join("key.pem"));
        std::fs::write(&c, EXPIRED).unwrap();
        std::fs::write(&k, OTHER_KEY).unwrap();
        let err = format!("{:#}", inspect_tls_files(&c, &k).unwrap_err());
        assert!(
            err.to_lowercase().contains("key") || err.contains("TLS"),
            "{err}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
