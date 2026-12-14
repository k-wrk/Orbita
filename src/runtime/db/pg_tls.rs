//! TLS support for the PostgreSQL driver.
//!
//! The `postgres` crate's synchronous API takes a TLS connector as a type
//! parameter, and `postgres::NoTls` disables encryption entirely — it ignores
//! `sslmode=require` in the URL. Connecting with it meant **every** PostgreSQL
//! connection travelled in cleartext, with the user and password in the clear,
//! and there was no configuration that could change that.
//!
//! This module implements `postgres::MakeTlsConnect` on top of **rustls**,
//! which Orbita already ships (through `reqwest`), so enabling TLS adds no new
//! dependency and no system OpenSSL requirement.
//!
//! The `sslmode` values follow libpq:
//!
//! | `sslmode`    | Behaviour                                                        |
//! | :--- | :--- |
//! | `disable`    | Plaintext.                                                       |
//! | `prefer`     | Try TLS; fall back to plaintext if the server refuses.           |
//! | `require`    | TLS, encrypt only — the server certificate is **not** verified.  |
//! | `verify-ca`  | TLS; the certificate chain must be trusted and the hostname must match. |
//! | `verify-full`| Same as `verify-ca`.                                            |
//!
//! `verify-ca` is implemented as `verify-full`: rustls validates the hostname
//! inside the certificate verifier, and there is no supported way to skip only
//! that check. The behaviour is therefore *stricter* than libpq's `verify-ca`,
//! never weaker.

use std::fmt;
use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};

/// TLS mode requested by the connection URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SslMode {
    Disable,
    Prefer,
    Require,
    VerifyCa,
    VerifyFull,
}

impl SslMode {
    /// Reads `sslmode` out of a PostgreSQL URL.
    ///
    /// An absent value falls back to `Prefer`, matching libpq's default.
    /// An unrecognised value falls back to `Require`, also matching libpq
    /// (which refuses to fall back to plaintext on an unknown mode).
    pub fn from_url(target: &str) -> Self {
        // Both shapes are supported: the URL form
        // (`postgres://host/db?sslmode=require`) and the libpq keyword/value
        // form (`host=localhost sslmode=require`).
        // For URLs without a query string, do NOT scan userinfo/host — a
        // password containing `&sslmode=disable` must never downgrade TLS.
        let query = if target.contains("://") {
            match target.split_once('?') {
                Some((_, q)) => q,
                None => return Self::Prefer,
            }
        } else {
            target
        };

        for part in query.split(['&', ' ']) {
            let mut kv = part.splitn(2, '=');
            let key = kv.next().unwrap_or("").trim();
            if !key.eq_ignore_ascii_case("sslmode") {
                continue;
            }
            let value = kv.next().unwrap_or("").trim().to_ascii_lowercase();
            return match value.as_str() {
                "disable" => Self::Disable,
                "allow" | "prefer" => Self::Prefer,
                "require" => Self::Require,
                "verify-ca" => Self::VerifyCa,
                "verify-full" => Self::VerifyFull,
                // An unknown mode must never silently fall back to plaintext.
                _ => Self::Require,
            };
        }
        Self::Prefer
    }

    /// Whether this mode encrypts the connection.
    pub fn is_encrypted(self) -> bool {
        !matches!(self, Self::Disable)
    }

    /// Whether the server certificate must chain to a trusted root.
    pub fn verifies_chain(self) -> bool {
        matches!(self, Self::VerifyCa | Self::VerifyFull)
    }
}

/// Builds a `rustls` client configuration.
///
/// `verify_chain` selects between the default verifier (chain + hostname must
/// be valid) and the "encrypt only" verifier used by `sslmode=require`.
fn client_config(verify_chain: bool) -> Result<Arc<ClientConfig>, String> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let builder = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("ob:db postgres TLS: {e}"))?;

    if !verify_chain {
        // `sslmode=require`: encrypt, but do not authenticate the server.
        let config = builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(NoVerification {
                provider: provider.clone(),
            }))
            .with_no_client_auth();
        return Ok(Arc::new(config));
    }

    let mut roots = RootCertStore::empty();
    let native = rustls_native_certs::load_native_certs();
    for err in &native.errors {
        eprintln!("ob:db postgres TLS: could not load a system certificate: {err}");
    }
    for cert in native.certs {
        let _ = roots.add(cert);
    }
    if roots.is_empty() {
        // Fall back to the bundled Mozilla roots (`webpki-roots`, already in the
        // dependency graph through `reqwest`).
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    }
    if roots.is_empty() {
        return Err(
            "ob:db postgres TLS: no trusted certificate roots available — install the system CA bundle or use sslmode=disable to connect without TLS"
                .to_string(),
        );
    }

    Ok(Arc::new(
        builder.with_root_certificates(roots).with_no_client_auth(),
    ))
}

/// A certificate verifier that accepts any server certificate.
///
/// Used **only** for `sslmode=require`, whose documented semantics are
/// "encrypt the connection but do not authenticate the server". It still
/// checks that the peer holds the private key for the certificate it
/// presented, by verifying the handshake signature.
#[derive(Debug)]
struct NoVerification {
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl ServerCertVerifier for NoVerification {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// The error type returned by the connector.
#[derive(Debug)]
pub struct TlsError(String);

impl fmt::Display for TlsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for TlsError {}

/// A local wrapper around the rustls stream.
///
/// `tokio_postgres::tls::TlsStream` is a foreign trait and the rustls stream is
/// a foreign type, so the orphan rule forbids implementing one for the other
/// directly. The wrapper is a local type, which makes the implementation legal —
/// the same trick `postgres-native-tls` uses.
pub struct RustlsStream {
    inner: tokio_rustls::client::TlsStream<postgres::Socket>,
}

impl tokio::io::AsyncRead for RustlsStream {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.get_mut().inner).poll_read(cx, buf)
    }
}

impl tokio::io::AsyncWrite for RustlsStream {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::pin::Pin::new(&mut self.get_mut().inner).poll_write(cx, buf)
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.get_mut().inner).poll_flush(cx)
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
}

impl postgres::tls::TlsStream for RustlsStream {
    /// rustls does not expose the TLS channel binding, so SCRAM authentication
    /// falls back to `SCRAM-SHA-256` instead of `SCRAM-SHA-256-PLUS`. The
    /// password itself is still never sent in the clear.
    fn channel_binding(&self) -> postgres::tls::ChannelBinding {
        postgres::tls::ChannelBinding::none()
    }
}

/// A `postgres::MakeTlsConnect` backed by rustls.
pub struct RustlsConnect {
    config: Arc<ClientConfig>,
}

/// A per-connection TLS connector, carrying the server name for SNI.
pub struct RustlsConnector {
    config: Arc<ClientConfig>,
    name: ServerName<'static>,
}

impl RustlsConnect {
    /// Builds a connector for the given TLS mode.
    pub fn new(mode: SslMode) -> Result<Self, String> {
        let config = client_config(mode.verifies_chain())?;
        Ok(Self { config })
    }
}

impl postgres::tls::MakeTlsConnect<postgres::Socket> for RustlsConnect {
    type Stream = RustlsStream;
    type TlsConnect = RustlsConnector;
    type Error = TlsError;

    fn make_tls_connect(&mut self, domain: &str) -> Result<Self::TlsConnect, Self::Error> {
        // `domain` is the host from the connection configuration; rustls uses
        // it for SNI and for the certificate name check.
        let name = ServerName::try_from(domain.to_string()).map_err(|e| {
            TlsError(format!(
                "ob:db postgres TLS: invalid server name '{domain}': {e}"
            ))
        })?;
        Ok(RustlsConnector {
            config: self.config.clone(),
            name,
        })
    }
}

impl postgres::tls::TlsConnect<postgres::Socket> for RustlsConnector {
    type Stream = RustlsStream;
    type Error = TlsError;
    type Future = std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Self::Stream, Self::Error>> + Send>,
    >;

    fn connect(self, stream: postgres::Socket) -> Self::Future {
        Box::pin(async move {
            let connector = tokio_rustls::TlsConnector::from(self.config);
            connector
                .connect(self.name, stream)
                .await
                .map(|inner| RustlsStream { inner })
                .map_err(|e| TlsError(format!("ob:db postgres TLS handshake failed: {e}")))
        })
    }
}

/// Rewrites the `sslmode` parameter to a value the `postgres` crate accepts.
///
/// The crate only understands `disable`, `prefer` and `require` — it rejects
/// `verify-ca` and `verify-full` while parsing the URL. Those two modes are
/// enforced by the TLS connector itself, so they are handed down as `require`
/// ("TLS is mandatory") while the connector performs the stricter verification.
pub fn rewrite_sslmode(target: &str, mode: SslMode) -> String {
    let value = match mode {
        SslMode::Disable => "disable",
        _ => "require",
    };

    // URL form: postgres://host/db?a=1&sslmode=require
    if target.contains("://") && !target.contains('?') {
        return format!("{target}?sslmode={value}");
    }
    if let Some((base, query)) = target.split_once('?') {
        let mut parts: Vec<String> = Vec::new();
        let mut saw_sslmode = false;
        for part in query.split('&') {
            if part.is_empty() {
                continue;
            }
            let key = part.split_once('=').map(|(k, _)| k).unwrap_or(part);
            if key.trim().eq_ignore_ascii_case("sslmode") {
                parts.push(format!("sslmode={value}"));
                saw_sslmode = true;
            } else {
                parts.push(part.to_string());
            }
        }
        if !saw_sslmode {
            parts.push(format!("sslmode={value}"));
        }
        return format!("{base}?{}", parts.join("&"));
    }

    // libpq keyword/value form: host=localhost dbname=app sslmode=require
    if !target.contains("://") && target.contains('=') {
        let mut parts: Vec<String> = Vec::new();
        let mut saw_sslmode = false;
        for part in target.split_whitespace() {
            let key = part.split_once('=').map(|(k, _)| k).unwrap_or(part);
            if key.trim().eq_ignore_ascii_case("sslmode") {
                parts.push(format!("sslmode={value}"));
                saw_sslmode = true;
            } else {
                parts.push(part.to_string());
            }
        }
        if !saw_sslmode {
            parts.push(format!("sslmode={value}"));
        }
        return parts.join(" ");
    }

    target.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_sslmode_from_the_url() {
        assert_eq!(
            SslMode::from_url("postgres://u:p@h:5432/db?sslmode=require"),
            SslMode::Require
        );
        assert_eq!(
            SslMode::from_url("postgres://u:p@h:5432/db?sslmode=disable"),
            SslMode::Disable
        );
        assert_eq!(
            SslMode::from_url("postgres://u:p@h:5432/db?sslmode=verify-full"),
            SslMode::VerifyFull
        );
        assert_eq!(
            SslMode::from_url("postgres://u:p@h:5432/db?sslmode=verify-ca"),
            SslMode::VerifyCa
        );
        // No sslmode -> prefer (libpq's default).
        assert_eq!(
            SslMode::from_url("postgres://u:p@h:5432/db"),
            SslMode::Prefer
        );
        // Other parameters are ignored.
        assert_eq!(
            SslMode::from_url("postgres://u:p@h:5432/db?application_name=ob&sslmode=disable"),
            SslMode::Disable
        );
        // Unknown mode -> require (never silently downgrade to plaintext).
        assert_eq!(
            SslMode::from_url("postgres://u:p@h:5432/db?sslmode=bogus"),
            SslMode::Require
        );
        // The libpq keyword/value form is supported too.
        assert_eq!(
            SslMode::from_url("host=localhost dbname=app sslmode=disable"),
            SslMode::Disable
        );
        assert_eq!(
            SslMode::from_url("host=localhost dbname=app sslmode=require"),
            SslMode::Require
        );
    }

    #[test]
    fn rewrites_sslmode_to_values_the_postgres_crate_accepts() {
        assert_eq!(
            rewrite_sslmode(
                "postgres://u:p@h:5432/db?sslmode=verify-full",
                SslMode::VerifyFull
            ),
            "postgres://u:p@h:5432/db?sslmode=require"
        );
        assert_eq!(
            rewrite_sslmode("postgres://u:p@h:5432/db?sslmode=disable", SslMode::Disable),
            "postgres://u:p@h:5432/db?sslmode=disable"
        );
        // Other parameters survive.
        assert_eq!(
            rewrite_sslmode(
                "postgres://u:p@h:5432/db?application_name=ob&sslmode=require",
                SslMode::Require
            ),
            "postgres://u:p@h:5432/db?application_name=ob&sslmode=require"
        );
        // A missing sslmode is added explicitly.
        assert_eq!(
            rewrite_sslmode("postgres://u:p@h:5432/db", SslMode::Prefer),
            "postgres://u:p@h:5432/db?sslmode=require"
        );
        // Keyword/value form.
        assert_eq!(
            rewrite_sslmode("host=h dbname=d sslmode=verify-full", SslMode::VerifyFull),
            "host=h dbname=d sslmode=require"
        );
    }

    #[test]
    fn only_disable_skips_encryption() {
        assert!(!SslMode::Disable.is_encrypted());
        assert!(SslMode::Prefer.is_encrypted());
        assert!(SslMode::Require.is_encrypted());
        assert!(SslMode::VerifyFull.is_encrypted());
    }
}
