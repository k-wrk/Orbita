use super::*;

pub(super) type WsStream =
    hyper_tungstenite::WebSocketStream<hyper_util::rt::TokioIo<hyper::upgrade::Upgraded>>;

struct WsSocket {
    stream: Arc<tokio::sync::Mutex<WsStream>>,
}

impl UserData for WsSocket {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_async_method("send", |_, this, msg: String| async move {
            let mut guard = this.stream.lock().await;
            guard
                .send(hyper_tungstenite::tungstenite::Message::Text(msg))
                .await
                .map_err(|e| mlua::Error::RuntimeError(format!("ws.send: {e}")))?;
            Ok(true)
        });

        methods.add_async_method("recv", |lua, this, ()| async move {
            let mut guard = this.stream.lock().await;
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

        methods.add_async_method("close", |_, this, ()| async move {
            let mut guard = this.stream.lock().await;
            let _ = guard.close(None).await;
            Ok(())
        });
    }
}

pub(super) fn handle_ws_upgrade(
    lua: Lua,
    req: Request<Incoming>,
    ws_fn: Function,
    remote_ip: String,
) -> Response<Full<Bytes>> {
    let path = req.uri().path().to_string();
    let query_str = req.uri().query().unwrap_or("").to_string();
    match hyper_tungstenite::upgrade(req, None) {
        Ok((resp, websocket)) => {
            tokio::spawn(async move {
                if let Ok(ws_stream) = websocket.await
                    && let Ok(req_tbl) = lua.create_table_with_capacity(0, 3)
                {
                    let _ = req_tbl.raw_set("path", path);
                    let _ = req_tbl.raw_set("query_string", query_str);
                    let _ = req_tbl.raw_set("remote_addr", remote_ip);
                    let socket = WsSocket {
                        stream: Arc::new(tokio::sync::Mutex::new(ws_stream)),
                    };
                    if let Ok(ud) = lua.create_userdata(socket)
                        && let Err(e) = ws_fn.call_async::<Value>((ud, req_tbl)).await
                    {
                        eprintln!("WebSocket handler error: {e}");
                    }
                }
            });
            resp.map(|_| Full::new(Bytes::new()))
        }
        Err(e) => plain_error_response(400, &format!("WebSocket upgrade failed: {e}")),
    }
}
