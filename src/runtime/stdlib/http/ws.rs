use super::*;

use futures_util::stream::{SplitSink, SplitStream};
use mlua::AnyUserData;

pub(super) type WsStream =
    hyper_tungstenite::WebSocketStream<hyper_util::rt::TokioIo<hyper::upgrade::Upgraded>>;

struct WsSocket {
    tx: Arc<tokio::sync::Mutex<SplitSink<WsStream, hyper_tungstenite::tungstenite::Message>>>,
    rx: Arc<tokio::sync::Mutex<SplitStream<WsStream>>>,
}

impl UserData for WsSocket {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        // The methods take the socket as a plain argument and copy the handles out of it before they wait. A method
        // that kept the userdata borrowed while it waited made a second call on the same socket fail with "error
        // borrowing userdata": the task that forwards a broadcast could not `send` while the handler waited in `recv`.
        methods.add_async_function("send", |_, (this, msg): (AnyUserData, String)| async move {
            let tx = this.borrow::<WsSocket>()?.tx.clone();
            let mut guard = tx.lock().await;
            guard
                .send(hyper_tungstenite::tungstenite::Message::Text(msg))
                .await
                .map_err(|e| mlua::Error::RuntimeError(format!("ws.send: {e}")))?;
            Ok(true)
        });

        methods.add_async_function("recv", |lua, this: AnyUserData| async move {
            let rx = this.borrow::<WsSocket>()?.rx.clone();
            let mut guard = rx.lock().await;
            while let Some(item) = guard.next().await {
                match item {
                    Ok(hyper_tungstenite::tungstenite::Message::Text(txt)) => {
                        return Ok(Value::String(lua.create_string(txt.as_bytes())?));
                    }
                    Ok(hyper_tungstenite::tungstenite::Message::Binary(bin)) => {
                        return Ok(Value::String(lua.create_string(&bin)?));
                    }
                    Ok(hyper_tungstenite::tungstenite::Message::Close(_)) => {
                        return Ok(Value::Nil);
                    }
                    Ok(_) => continue,
                    Err(_) => return Ok(Value::Nil),
                }
            }
            Ok(Value::Nil)
        });

        methods.add_async_function("close", |_, this: AnyUserData| async move {
            let tx = this.borrow::<WsSocket>()?.tx.clone();
            let mut guard = tx.lock().await;
            let _ = guard.close().await;
            Ok(())
        });
    }
}

pub(super) fn handle_ws_upgrade(
    lua: Lua,
    req: Request<Incoming>,
    ws_fn: Function,
    remote_ip: String,
) -> Response<RespBody> {
    let path = req.uri().path().to_string();
    let query_str = req.uri().query().unwrap_or("").to_string();
    // The headers of the upgrade request (names in lower case), so that an authorizer can read the
    // session cookie and check `origin`.
    let headers: Vec<(String, String)> = req
        .headers()
        .iter()
        .filter_map(|(k, v)| Some((k.as_str().to_string(), v.to_str().ok()?.to_string())))
        .collect();
    let ws_cfg = hyper_tungstenite::tungstenite::protocol::WebSocketConfig {
        max_message_size: Some(1024 * 1024), // 1 MiB
        max_frame_size: Some(256 * 1024),    // 256 KiB
        ..Default::default()
    };
    match hyper_tungstenite::upgrade(req, Some(ws_cfg)) {
        Ok((resp, websocket)) => {
            tokio::spawn(async move {
                if let Ok(ws_stream) = websocket.await
                    && let Ok(req_tbl) = lua.create_table_with_capacity(0, 5)
                {
                    let _ = req_tbl.raw_set("path", path);
                    let _ = req_tbl.raw_set("query_string", query_str);
                    let _ = req_tbl.raw_set("remote_addr", remote_ip);
                    if let (Ok(h), Ok(c)) = (lua.create_table(), lua.create_table()) {
                        for (name, value) in &headers {
                            if name == "cookie" {
                                for pair in value.split(';') {
                                    if let Some((k, v)) = pair.trim().split_once('=') {
                                        let _ = c.raw_set(k.to_string(), v.to_string());
                                    }
                                }
                            }
                            let _ = h.raw_set(name.clone(), value.clone());
                        }
                        let _ = req_tbl.raw_set("headers", h);
                        let _ = req_tbl.raw_set("cookies", c);
                    }
                    let (tx, rx) = ws_stream.split();
                    let socket = WsSocket {
                        tx: Arc::new(tokio::sync::Mutex::new(tx)),
                        rx: Arc::new(tokio::sync::Mutex::new(rx)),
                    };
                    if let Ok(ud) = lua.create_userdata(socket)
                        && let Err(e) = ws_fn.call_async::<Value>((ud, req_tbl)).await
                    {
                        eprintln!("WebSocket handler error: {e}");
                    }
                }
            });
            resp.map(|_| full_body(Bytes::new()))
        }
        Err(e) => plain_error_response(400, &format!("WebSocket upgrade failed: {e}")),
    }
}
