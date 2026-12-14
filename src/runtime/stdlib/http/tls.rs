//! Native TLS (rustls + HTTP/1.1 & HTTP/2 ALPN) and ACME HTTP-01 challenge helper (OPS-02).

use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as AutoServerBuilder;
use mlua::{Table, Value};
use tokio::net::TcpStream;
use tokio_rustls::TlsAcceptor;

/// Resolves optional TLS acceptor and ACME HTTP-01 challenge dir from Lua `opts` or `[server]` config.
pub(super) fn resolve_server_tls_and_acme(
    opts: &Value,
    server_cfg: &crate::config::ServerConfig,
    project_dir: &Path,
) -> mlua::Result<(Option<TlsAcceptor>, Option<PathBuf>)> {
    let from_opts = match opts {
        Value::Table(tbl) => tbl.get::<Table>("tls").ok().and_then(|t| {
            let cert = t.get::<String>("cert").ok()?;
            let key = t.get::<String>("key").ok()?;
            Some((cert, key))
        }),
        _ => None,
    };
    let pair = from_opts.or_else(|| {
        if !server_cfg.tls_cert.is_empty() && !server_cfg.tls_key.is_empty() {
            Some((server_cfg.tls_cert.clone(), server_cfg.tls_key.clone()))
        } else {
            None
        }
    });
    let acceptor = if let Some((cert_s, key_s)) = pair {
        let resolve = |s: &str| {
            let p = PathBuf::from(s);
            if p.is_absolute() {
                p
            } else {
                project_dir.join(p)
            }
        };
        Some(
            load_tls_acceptor(&resolve(&cert_s), &resolve(&key_s))
                .map_err(|e| mlua::Error::RuntimeError(format!("http.serve tls: {e:#}")))?,
        )
    } else {
        None
    };
    let acme_dir = if !server_cfg.acme_cache_dir.is_empty() {
        let p = PathBuf::from(&server_cfg.acme_cache_dir);
        Some(if p.is_absolute() {
            p
        } else {
            project_dir.join(p)
        })
    } else if !server_cfg.acme_domain.is_empty() {
        Some(project_dir.join("storage/acme"))
    } else {
        None
    };
    Ok((acceptor, acme_dir))
}

/// Performs the TLS handshake and serves HTTP/1.1 + HTTP/2 over the TLS stream.
pub(super) async fn serve_tls_connection<S, B>(acceptor: TlsAcceptor, stream: TcpStream, service: S)
where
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
    let tls_stream = match acceptor.accept(stream).await {
        Ok(s) => s,
        Err(e) => {
            eprintln!("TLS handshake error: {e}");
            return;
        }
    };
    let mut builder = AutoServerBuilder::new(TokioExecutor::new());
    builder
        .http1()
        .timer(hyper_util::rt::TokioTimer::new())
        .header_read_timeout(Duration::from_secs(15));
    builder.http2().max_concurrent_streams(100);
    if let Err(e) = builder
        .serve_connection_with_upgrades(TokioIo::new(tls_stream), service)
        .await
    {
        let msg = e.to_string();
        if !msg.contains("connection closed before message completed") {
            eprintln!("HTTPS connection error: {msg}");
        }
    }
}

/// Parses a PEM certificate chain and private key, returning the number of certificates
/// loaded. Used by both `http.serve` and `ob doctor`.
pub fn validate_tls_files(cert_path: &Path, key_path: &Path) -> Result<usize> {
    let (certs, _key) = read_pem_pair(cert_path, key_path)?;
    Ok(certs.len())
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

/// Serves an ACME HTTP-01 challenge token from `<cache_dir>/<token>` when a request hits
/// `/.well-known/acme-challenge/<token>`.
pub fn resolve_acme_challenge(cache_dir: &Path, req_path: &str) -> Option<String> {
    let token = req_path.strip_prefix("/.well-known/acme-challenge/")?;
    if token.is_empty()
        || !token
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return None;
    }
    std::fs::read_to_string(cache_dir.join(token)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acme_challenge_rejects_traversal_and_serves_valid_token() {
        let dir = std::env::temp_dir().join(format!("orbita-acme-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("tok_123-abc"), "key-auth-payload").unwrap();

        assert_eq!(
            resolve_acme_challenge(&dir, "/.well-known/acme-challenge/tok_123-abc"),
            Some("key-auth-payload".to_string())
        );
        assert_eq!(
            resolve_acme_challenge(&dir, "/.well-known/acme-challenge/../secret"),
            None
        );
        assert_eq!(resolve_acme_challenge(&dir, "/other"), None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn validate_tls_files_rejects_missing_and_invalid_pem() {
        let dir = std::env::temp_dir().join(format!("orbita-tls-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let c = dir.join("cert.pem");
        let k = dir.join("key.pem");
        std::fs::write(&c, "not a pem").unwrap();
        std::fs::write(&k, "not a key").unwrap();

        assert!(validate_tls_files(&c, &k).is_err());
        assert!(validate_tls_files(&dir.join("missing.pem"), &k).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
