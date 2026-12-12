use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use mlua::{
    Function, Lua, LuaSerdeExt, ObjectLike, RegistryKey, Result as LuaResult, Table, Value,
};
use tokio::sync::broadcast;

#[derive(Clone, Debug, serde::Serialize)]
struct BroadcastRecord {
    channel: String,
    event: String,
    data: serde_json::Value,
}

struct BroadcastHub {
    channels: RwLock<HashMap<String, broadcast::Sender<String>>>,
    presence: RwLock<HashMap<String, HashMap<String, serde_json::Value>>>,
}

impl BroadcastHub {
    fn new() -> Self {
        Self {
            channels: RwLock::new(HashMap::new()),
            presence: RwLock::new(HashMap::new()),
        }
    }

    fn sender_for(&self, channel: &str) -> broadcast::Sender<String> {
        if let Some(tx) = self.channels.read().unwrap().get(channel) {
            return tx.clone();
        }
        let mut map = self.channels.write().unwrap();
        map.entry(channel.to_string())
            .or_insert_with(|| broadcast::channel(256).0)
            .clone()
    }

    fn publish(&self, channel: &str, event: &str, data: serde_json::Value) -> usize {
        let envelope = serde_json::json!({
            "channel": channel,
            "event": event,
            "data": data,
        })
        .to_string();
        let tx = self.sender_for(channel);
        tx.send(envelope).unwrap_or(0)
    }

    fn subscribe(&self, channel: &str) -> broadcast::Receiver<String> {
        self.sender_for(channel).subscribe()
    }

    fn join_presence(&self, channel: &str, member_id: String, info: serde_json::Value) {
        {
            let mut p = self.presence.write().unwrap();
            p.entry(channel.to_string())
                .or_default()
                .insert(member_id.clone(), info.clone());
        }
        self.publish(
            channel,
            "presence.joined",
            serde_json::json!({ "id": member_id, "member": info }),
        );
    }

    fn leave_presence(&self, channel: &str, member_id: &str) {
        let removed = {
            let mut p = self.presence.write().unwrap();
            p.get_mut(channel).and_then(|m| m.remove(member_id))
        };
        if let Some(info) = removed {
            self.publish(
                channel,
                "presence.left",
                serde_json::json!({ "id": member_id, "member": info }),
            );
        }
    }

    fn members(&self, channel: &str) -> Vec<serde_json::Value> {
        self.presence
            .read()
            .unwrap()
            .get(channel)
            .map(|m| m.values().cloned().collect())
            .unwrap_or_default()
    }
}

static HUB: OnceLock<BroadcastHub> = OnceLock::new();
static FAKE_BROADCAST: OnceLock<Mutex<Option<Vec<BroadcastRecord>>>> = OnceLock::new();

fn hub() -> &'static BroadcastHub {
    HUB.get_or_init(BroadcastHub::new)
}

fn fake_broadcast_store() -> &'static Mutex<Option<Vec<BroadcastRecord>>> {
    FAKE_BROADCAST.get_or_init(|| Mutex::new(None))
}

/// Matching simples de wildcard para padrões como `"private:order.*"` ou `"presence:room.*"`.
pub fn match_channel_pattern(pattern: &str, channel: &str) -> Option<String> {
    if let Some(prefix) = pattern.strip_suffix('*') {
        channel.strip_prefix(prefix).map(|rest| rest.to_string())
    } else if pattern == channel {
        Some(String::new())
    } else {
        None
    }
}

pub fn build_broadcast_module(lua: &Lua) -> LuaResult<Table> {
    let authorizers: Arc<RwLock<Vec<(String, RegistryKey)>>> = Arc::new(RwLock::new(Vec::new()));
    let t = lua.create_table()?;

    // broadcast.authorize(pattern, fn(req, param) -> bool | member_table)
    {
        let auths = authorizers.clone();
        t.set(
            "authorize",
            lua.create_function(move |lua, (pattern, func): (String, Function)| {
                let key = lua.create_registry_value(func)?;
                let mut guard = auths.write().unwrap();
                if let Some(existing) = guard.iter_mut().find(|(p, _)| p == &pattern) {
                    existing.1 = key;
                } else {
                    guard.push((pattern, key));
                }
                Ok(true)
            })?,
        )?;
    }

    // broadcast.to(channel, event, data?) -> subscriber_count
    t.set(
        "to",
        lua.create_function(
            |_, (channel, event, data): (String, String, Option<Value>)| {
                let json_data = match data {
                    Some(v) if !matches!(v, Value::Nil) => {
                        serde_json::to_value(&v).unwrap_or(serde_json::Value::Null)
                    }
                    _ => serde_json::Value::Null,
                };

                if let Ok(mut guard) = fake_broadcast_store().lock() {
                    if let Some(records) = guard.as_mut() {
                        records.push(BroadcastRecord {
                            channel,
                            event,
                            data: json_data,
                        });
                        return Ok(1usize);
                    }
                }

                Ok(hub().publish(&channel, &event, json_data))
            },
        )?,
    )?;

    // broadcast.members(channel) -> list of presence members
    t.set(
        "members",
        lua.create_function(|lua, channel: String| {
            let members = hub().members(&channel);
            let out = lua.create_table()?;
            for (i, m) in members.into_iter().enumerate() {
                out.set(i + 1, lua.to_value(&m)?)?;
            }
            Ok(out)
        })?,
    )?;

    // broadcast.check_auth(channel, req) -> (allowed: bool, member_info?: table)
    {
        let auths = authorizers.clone();
        t.set(
            "check_auth",
            lua.create_function(move |lua, (channel, req): (String, Option<Value>)| {
                if !channel.starts_with("private:") && !channel.starts_with("presence:") {
                    return Ok((true, Value::Nil));
                }
                let guard = auths.read().unwrap();
                for (pat, key) in guard.iter() {
                    if let Some(capture) = match_channel_pattern(pat, &channel) {
                        let func: Function = lua.registry_value(key)?;
                        let res: Value = func.call((req.unwrap_or(Value::Nil), capture))?;
                        return match res {
                            Value::Boolean(false) | Value::Nil => Ok((false, Value::Nil)),
                            Value::Boolean(true) => Ok((true, Value::Nil)),
                            other => Ok((true, other)),
                        };
                    }
                }
                Ok((false, Value::Nil))
            })?,
        )?;
    }

    // broadcast.join_presence(channel, member_id, info) / leave_presence(channel, member_id)
    t.set(
        "join_presence",
        lua.create_function(|_, (channel, member_id, info): (String, String, Value)| {
            let json_info = serde_json::to_value(&info).unwrap_or(serde_json::Value::Null);
            hub().join_presence(&channel, member_id, json_info);
            Ok(true)
        })?,
    )?;

    t.set(
        "leave_presence",
        lua.create_function(|_, (channel, member_id): (String, String)| {
            hub().leave_presence(&channel, &member_id);
            Ok(true)
        })?,
    )?;

    // broadcast.subscribe_once(channel, timeout_ms?) -> envelope_table | nil (útil em testes e SSE)
    t.set(
        "subscribe_once",
        lua.create_async_function(
            |lua, (channel, timeout_ms): (String, Option<u64>)| async move {
                let mut rx = hub().subscribe(&channel);
                let ms = timeout_ms.unwrap_or(1000);
                match tokio::time::timeout(std::time::Duration::from_millis(ms), rx.recv()).await {
                    Ok(Ok(msg)) => {
                        let parsed: serde_json::Value =
                            serde_json::from_str(&msg).unwrap_or(serde_json::Value::Null);
                        lua.to_value(&parsed)
                    }
                    _ => Ok(Value::Nil),
                }
            },
        )?,
    )?;

    // broadcast.ws_handler() -> async function(ws, req) para http.serve({ ws = broadcast.ws_handler() }, ...)
    {
        let auths = authorizers.clone();
        t.set(
            "ws_handler",
            lua.create_function(move |lua, ()| {
                let auths = auths.clone();
                lua.create_async_function(move |lua, (ws, req): (Value, Table)| {
                    let auths = auths.clone();
                    async move {
                        let Value::UserData(ws_ud) = ws else {
                            return Err(mlua::Error::RuntimeError(
                                "broadcast.ws_handler expects a WebSocket userdata".into(),
                            ));
                        };
                        let send_fn: Function = ws_ud.get("send")?;
                        let recv_fn: Function = ws_ud.get("recv")?;

                        // Forwarders ativos para este socket: channel -> (JoinHandle, Option<member_id>)
                        let mut subs: HashMap<
                            String,
                            (tokio::task::JoinHandle<()>, Option<String>),
                        > = HashMap::new();

                        loop {
                            let msg_val: Value = recv_fn.call_async(ws_ud.clone()).await?;
                            let Value::String(raw) = msg_val else {
                                break; // conexão fechada
                            };
                            let text = raw.to_str()?.to_string();
                            let Ok(cmd) = serde_json::from_str::<serde_json::Value>(&text) else {
                                continue;
                            };
                            let action = cmd.get("action").and_then(|v| v.as_str()).unwrap_or("");
                            match action {
                                "ping" => {
                                    let _ = send_fn
                                        .call_async::<Value>((
                                            ws_ud.clone(),
                                            "{\"event\":\"pong\"}",
                                        ))
                                        .await;
                                }
                                "subscribe" => {
                                    let Some(channel) = cmd.get("channel").and_then(|v| v.as_str())
                                    else {
                                        continue;
                                    };
                                    let channel = channel.to_string();
                                    let mut authorized = !channel.starts_with("private:")
                                        && !channel.starts_with("presence:");
                                    let mut presence_member: Option<(String, serde_json::Value)> =
                                        None;

                                    if !authorized {
                                        let guard = auths.read().unwrap();
                                        for (pat, key) in guard.iter() {
                                            if let Some(capture) =
                                                match_channel_pattern(pat, &channel)
                                            {
                                                let func: Function = lua.registry_value(key)?;
                                                let res: Value =
                                                    func.call((req.clone(), capture))?;
                                                match res {
                                                    Value::Boolean(false) | Value::Nil => {
                                                        authorized = false;
                                                    }
                                                    Value::Boolean(true) => {
                                                        authorized = true;
                                                    }
                                                    other => {
                                                        authorized = true;
                                                        let info = serde_json::to_value(&other)
                                                            .unwrap_or(serde_json::Value::Null);
                                                        let mid = info
                                                            .get("id")
                                                            .map(|v| {
                                                                v.to_string()
                                                                    .trim_matches('"')
                                                                    .to_string()
                                                            })
                                                            .unwrap_or_else(|| "anon".into());
                                                        presence_member = Some((mid, info));
                                                    }
                                                }
                                                break;
                                            }
                                        }
                                    }

                                    if !authorized {
                                        let err_msg = serde_json::json!({
                                            "event": "error",
                                            "channel": channel,
                                            "message": "unauthorized",
                                        })
                                        .to_string();
                                        let _ = send_fn
                                            .call_async::<Value>((ws_ud.clone(), err_msg))
                                            .await;
                                        continue;
                                    }

                                    if let Some((old_handle, old_mid)) = subs.remove(&channel) {
                                        old_handle.abort();
                                        if let Some(mid) = old_mid {
                                            hub().leave_presence(&channel, &mid);
                                        }
                                    }

                                    let mut rx = hub().subscribe(&channel);
                                    let mut tracked_mid = None;
                                    if channel.starts_with("presence:") {
                                        if let Some((mid, info)) = presence_member {
                                            hub().join_presence(&channel, mid.clone(), info);
                                            tracked_mid = Some(mid);
                                        }
                                    }

                                    let send_clone = send_fn.clone();
                                    let ws_clone = ws_ud.clone();
                                    let handle = tokio::spawn(async move {
                                        while let Ok(envelope) = rx.recv().await {
                                            if send_clone
                                                .call_async::<Value>((ws_clone.clone(), envelope))
                                                .await
                                                .is_err()
                                            {
                                                break;
                                            }
                                        }
                                    });
                                    subs.insert(channel.clone(), (handle, tracked_mid));

                                    let ack = serde_json::json!({
                                        "event": "subscribed",
                                        "channel": channel,
                                        "members": if channel.starts_with("presence:") {
                                            serde_json::Value::Array(hub().members(&channel))
                                        } else {
                                            serde_json::Value::Null
                                        },
                                    })
                                    .to_string();
                                    let _ = send_fn.call_async::<Value>((ws_ud.clone(), ack)).await;
                                }
                                "unsubscribe" => {
                                    if let Some(channel) =
                                        cmd.get("channel").and_then(|v| v.as_str())
                                    {
                                        if let Some((handle, mid)) = subs.remove(channel) {
                                            handle.abort();
                                            if let Some(m) = mid {
                                                hub().leave_presence(channel, &m);
                                            }
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }

                        // Cleanup na desconexão
                        for (channel, (handle, mid)) in subs {
                            handle.abort();
                            if let Some(m) = mid {
                                hub().leave_presence(&channel, &m);
                            }
                        }
                        Ok(())
                    }
                })
            })?,
        )?;
    }

    // broadcast.fake() / restore() / sent() / assert_sent(channel, event?)
    t.set(
        "fake",
        lua.create_function(|_, ()| {
            let mut g = fake_broadcast_store().lock().unwrap();
            *g = Some(Vec::new());
            Ok(true)
        })?,
    )?;

    t.set(
        "restore",
        lua.create_function(|_, ()| {
            let mut g = fake_broadcast_store().lock().unwrap();
            *g = None;
            Ok(true)
        })?,
    )?;

    t.set(
        "sent",
        lua.create_function(|lua, ()| {
            let g = fake_broadcast_store().lock().unwrap();
            let out = lua.create_table()?;
            if let Some(list) = g.as_ref() {
                for (i, item) in list.iter().enumerate() {
                    out.set(i + 1, lua.to_value(item)?)?;
                }
            }
            Ok(out)
        })?,
    )?;

    t.set(
        "assert_sent",
        lua.create_function(|_, (channel, event_opt): (String, Option<String>)| {
            let g = fake_broadcast_store().lock().unwrap();
            let Some(list) = g.as_ref() else {
                return Err(mlua::Error::RuntimeError(
                    "broadcast.assert_sent: call broadcast.fake() first".into(),
                ));
            };
            let ok = list.iter().any(|r| {
                r.channel == channel
                    && match &event_opt {
                        Some(ev) => &r.event == ev,
                        None => true,
                    }
            });
            if !ok {
                return Err(mlua::Error::RuntimeError(format!(
                    "broadcast.assert_sent: no event found on channel '{channel}'"
                )));
            }
            Ok(true)
        })?,
    )?;

    Ok(t)
}
