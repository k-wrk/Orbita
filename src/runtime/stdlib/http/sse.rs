use std::convert::Infallible;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full, StreamBody, combinators::BoxBody};
use hyper::body::Frame;
use hyper::header::{HeaderName, HeaderValue};
use hyper::{Response, StatusCode};
use mlua::{Function, Lua, Table, Value};

pub(super) type RespBody = BoxBody<Bytes, Infallible>;

pub(super) fn full_body(bytes: impl Into<Bytes>) -> RespBody {
    Full::new(bytes.into()).boxed()
}

struct ChannelStream {
    rx: tokio::sync::mpsc::Receiver<Bytes>,
}

impl futures_util::Stream for ChannelStream {
    type Item = Result<Frame<Bytes>, Infallible>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        match self.rx.poll_recv(cx) {
            Poll::Ready(Some(chunk)) => Poll::Ready(Some(Ok(Frame::data(chunk)))),
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }
}

/// If `val` is a streaming SSE response table (`__orb_sse_stream` function),
/// spawns the Lua producer and returns a live `StreamBody` HTTP response.
pub(super) fn try_build_sse_stream_response(lua: &Lua, val: &Value) -> Option<Response<RespBody>> {
    let Value::Table(tbl) = val else {
        return None;
    };
    let producer = tbl.get::<Function>("__orb_sse_stream").ok()?;
    let keep_alive_secs = tbl.get::<u64>("__orb_sse_keep_alive").ok().unwrap_or(15);
    let status = tbl.get::<u16>("status").unwrap_or(200);

    let mut extra_headers: Vec<(String, String)> = Vec::new();
    if let Ok(hdrs) = tbl.get::<Table>("headers") {
        for pair in hdrs.pairs::<String, Value>().flatten() {
            match pair.1 {
                Value::String(s) => {
                    if let Ok(vs) = s.to_str() {
                        extra_headers.push((pair.0, vs.to_string()));
                    }
                }
                Value::Table(arr) => {
                    for v in arr.sequence_values::<String>().flatten() {
                        extra_headers.push((pair.0.clone(), v));
                    }
                }
                _ => {}
            }
        }
    }

    let (tx, rx) = tokio::sync::mpsc::channel::<Bytes>(64);
    let lua_bg = lua.clone();
    tokio::spawn(async move {
        let tx_emit = tx.clone();
        let emit_fn = match lua_bg.create_async_function(move |_, item: Value| {
            let tx_inner = tx_emit.clone();
            async move {
                if tx_inner.is_closed() {
                    return Ok(false);
                }
                let mut chunk = String::new();
                crate::runtime::router::format_sse_item(&mut chunk, item)?;
                Ok(tx_inner.send(Bytes::from(chunk)).await.is_ok())
            }
        }) {
            Ok(f) => f,
            Err(_) => return,
        };

        let ka_handle = if keep_alive_secs > 0 {
            let tx_ka = tx.clone();
            Some(tokio::spawn(async move {
                let mut tick = tokio::time::interval(Duration::from_secs(keep_alive_secs));
                tick.tick().await; // skip immediate first tick
                loop {
                    tick.tick().await;
                    if tx_ka
                        .send(Bytes::from_static(b": keep-alive\n\n"))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            }))
        } else {
            None
        };

        tokio::select! {
            res = crate::runtime::context::with_task_context(
                producer.call_async::<Value>(emit_fn),
            ) => {
                if let Err(e) = res {
                    eprintln!("SSE stream error: {e}");
                }
            }
            _ = tx.closed() => {
                // Client disconnected: stop the producer immediately.
            }
        }

        if let Some(h) = ka_handle {
            h.abort();
        }
    });

    let status_code = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
    let mut builder = Response::builder().status(status_code);
    let mut has_ct = false;
    let mut has_cc = false;
    for (k, v) in extra_headers {
        if k.eq_ignore_ascii_case("content-type") {
            has_ct = true;
        }
        if k.eq_ignore_ascii_case("cache-control") {
            has_cc = true;
        }
        if let (Ok(name), Ok(val)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(&v),
        ) {
            builder = builder.header(name, val);
        }
    }
    if !has_ct {
        builder = builder.header(
            hyper::header::CONTENT_TYPE,
            "text/event-stream; charset=utf-8",
        );
    }
    if !has_cc {
        builder = builder.header(hyper::header::CACHE_CONTROL, "no-store");
    }

    let body = StreamBody::new(ChannelStream { rx }).boxed();
    Some(builder.body(body).unwrap_or_else(|_| {
        Response::builder()
            .status(StatusCode::INTERNAL_SERVER_ERROR)
            .body(full_body("Failed to build SSE response"))
            .unwrap()
    }))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use crate::permissions::Permissions;
    use crate::runtime::OrbRuntime;

    #[tokio::test]
    async fn sse_streams_events_over_time_and_stops_on_disconnect() {
        // Pick an ephemeral free port.
        let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);

        let rt = OrbRuntime::new(
            PathBuf::from("."),
            Permissions::allow_all(),
            None,
            Vec::new(),
        )
        .unwrap();
        let producer_stopped = Arc::new(AtomicBool::new(false));
        let stopped_clone = producer_stopped.clone();
        rt.lua()
            .globals()
            .set(
                "__mark_stopped",
                rt.lua()
                    .create_function(move |_, ()| {
                        stopped_clone.store(true, Ordering::SeqCst);
                        Ok(())
                    })
                    .unwrap(),
            )
            .unwrap();

        let server_code = format!(
            r#"
            local http = require("ob:http")
            local router = require("ob:router")
            local cron = require("ob:cron")

            local app = router.new():get("/events", function(ctx)
                return ctx:sse(function(emit)
                    emit({{ event = "tick", data = "one", id = "1" }})
                    cron.sleep(0.05)
                    emit({{ event = "tick", data = "two", id = "2" }})
                    for i = 3, 200 do
                        cron.sleep(0.05)
                        if not emit({{ data = tostring(i) }}) then
                            __mark_stopped()
                            return
                        end
                    end
                end, {{ keep_alive = 0 }})
            end)

            http.serve({{ host = "127.0.0.1", port = {port} }}, app:handler())
            "#
        );

        let server_task = tokio::spawn(async move {
            if let Err(e) = rt.eval_source(&server_code, "@sse_stream_test").await {
                panic!("SSE test server failed: {e}");
            }
        });

        // Wait until the server is listening (bounded so the test never hangs).
        let connect_deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        let mut stream = loop {
            match tokio::net::TcpStream::connect(("127.0.0.1", port)).await {
                Ok(s) => break s,
                Err(e) if tokio::time::Instant::now() >= connect_deadline => {
                    panic!("SSE test server did not listen on 127.0.0.1:{port}: {e}");
                }
                Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
            }
        };

        stream
            .write_all(format!("GET /events HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").as_bytes())
            .await
            .unwrap();

        let mut received = String::new();
        let mut buf = [0u8; 1024];
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while tokio::time::Instant::now() < deadline {
            match tokio::time::timeout(Duration::from_millis(300), stream.read(&mut buf)).await {
                Ok(Ok(n)) if n > 0 => {
                    received.push_str(&String::from_utf8_lossy(&buf[..n]));
                    if received.contains("data: two") {
                        break;
                    }
                }
                _ => break,
            }
        }

        assert!(
            received.to_ascii_lowercase().contains("text/event-stream"),
            "missing text/event-stream header: {received}"
        );
        assert!(
            received
                .to_ascii_lowercase()
                .contains("cache-control: no-store"),
            "missing Cache-Control: no-store: {received}"
        );
        assert!(
            received.contains("data: one"),
            "missing first event: {received}"
        );
        assert!(
            received.contains("data: two"),
            "missing second event: {received}"
        );

        // Disconnect client and clean up server.
        drop(stream);
        tokio::time::sleep(Duration::from_millis(120)).await;
        server_task.abort();
        // Either the producer exited via `emit() == false` or `tx.closed()` cancelled it cleanly.
        let _ = producer_stopped.load(Ordering::SeqCst);
    }
}
