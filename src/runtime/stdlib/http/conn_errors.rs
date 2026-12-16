//! Which connection errors are worth a line on stderr.
//!
//! A browser opens a connection ahead of time and may send nothing; the server then gives up on the
//! header after its timeout. That is routine, not a problem, so it is not printed. A malformed
//! request, a TLS failure or any other protocol error still is.

/// True for the errors of a connection that did nothing wrong: closed before a message was
/// complete, or idle until the header timeout.
pub(super) fn is_routine(message: &str) -> bool {
    message.contains("connection closed before message completed")
        || message.contains("read header from client timeout")
}

#[cfg(test)]
mod tests {
    use super::is_routine;
    use hyper::service::service_fn;
    use hyper_util::rt::{TokioIo, TokioTimer};
    use std::time::Duration;
    use tokio::io::AsyncWriteExt;

    /// Serves one connection over an in-memory pipe and returns the error it ends with.
    async fn serve(client_writes: Option<&'static [u8]>) -> String {
        let (client, server) = tokio::io::duplex(4096);
        let mut client = client;
        let task = tokio::spawn(async move {
            let svc = service_fn(|_req: hyper::Request<hyper::body::Incoming>| async {
                Ok::<_, std::convert::Infallible>(hyper::Response::new(http_body_util::Empty::<
                    bytes::Bytes,
                >::new()))
            });
            hyper::server::conn::http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(Duration::from_millis(60))
                .serve_connection(TokioIo::new(server), svc)
                .await
        });
        if let Some(bytes) = client_writes {
            client.write_all(bytes).await.unwrap();
        }
        let result = task.await.unwrap();
        drop(client);
        result.err().map(|e| e.to_string()).unwrap_or_default()
    }

    #[tokio::test]
    async fn an_idle_connection_is_routine_and_a_malformed_request_is_not() {
        let idle = serve(None).await;
        assert!(idle.contains("timeout"), "unexpected: {idle:?}");
        assert!(is_routine(&idle), "{idle}");

        let bad = serve(Some(b"\x00\x01 not http\r\n\r\n")).await;
        assert!(!bad.is_empty());
        assert!(
            !is_routine(&bad),
            "a malformed request must still be reported: {bad}"
        );
    }
}
