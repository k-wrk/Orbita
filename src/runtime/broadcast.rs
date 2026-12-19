use std::collections::HashMap;
use std::sync::{Arc, Mutex, Once, OnceLock, RwLock};

use mlua::{
    Function, Lua, LuaSerdeExt, ObjectLike, RegistryKey, Result as LuaResult, Table, Value,
};
use tokio::sync::broadcast;
use tokio::sync::mpsc::UnboundedSender;

use crate::runtime::relay::Frame;

#[derive(Clone, Debug, serde::Serialize)]
struct BroadcastRecord {
    channel: String,
    event: String,
    data: serde_json::Value,
}

pub(crate) struct BroadcastHub {
    channels: RwLock<HashMap<String, broadcast::Sender<String>>>,
    presence: RwLock<HashMap<String, HashMap<String, serde_json::Value>>>,
    /// Where a worker of a cluster sends what it publishes; empty in a process that serves alone.
    relay: OnceLock<UnboundedSender<Frame>>,
}

impl BroadcastHub {
    pub(crate) fn new() -> Self {
        Self {
            channels: RwLock::new(HashMap::new()),
            presence: RwLock::new(HashMap::new()),
            relay: OnceLock::new(),
        }
    }

    /// Connects this hub to the cluster relay. False when it already is.
    pub(crate) fn attach_relay(&self, tx: UnboundedSender<Frame>) -> bool {
        self.relay.set(tx).is_ok()
    }

    fn relay_send(&self, frame: Frame) {
        if let Some(tx) = self.relay.get() {
            let _ = tx.send(frame);
        }
    }

    /// What another worker published or changed: applied here and not sent on again.
    pub(crate) fn apply_remote(&self, frame: Frame) {
        match frame {
            Frame::Msg {
                channel,
                event,
                data,
            } => {
                self.deliver(&channel, &event, data);
            }
            Frame::PresenceJoin { channel, id, info } => {
                self.presence
                    .write()
                    .unwrap()
                    .entry(channel)
                    .or_default()
                    .insert(id, info);
            }
            Frame::PresenceLeave { channel, id } => {
                if let Some(members) = self.presence.write().unwrap().get_mut(&channel) {
                    members.remove(&id);
                }
            }
            Frame::Hello { .. } => {}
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

    /// Publishes to the subscribers of this process and, in a cluster, to those of the other workers.
    pub(crate) fn publish(&self, channel: &str, event: &str, data: serde_json::Value) -> usize {
        self.relay_send(Frame::Msg {
            channel: channel.to_string(),
            event: event.to_string(),
            data: data.clone(),
        });
        self.deliver(channel, event, data)
    }

    /// Delivery to the subscribers of this process only.
    fn deliver(&self, channel: &str, event: &str, data: serde_json::Value) -> usize {
        let envelope = serde_json::json!({
            "channel": channel,
            "event": event,
            "data": data,
        })
        .to_string();
        let tx = self.sender_for(channel);
        tx.send(envelope).unwrap_or(0)
    }

    pub(crate) fn subscribe(&self, channel: &str) -> broadcast::Receiver<String> {
        self.sender_for(channel).subscribe()
    }

    pub(crate) fn join_presence(&self, channel: &str, member_id: String, info: serde_json::Value) {
        self.relay_send(Frame::PresenceJoin {
            channel: channel.to_string(),
            id: member_id.clone(),
            info: info.clone(),
        });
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

    pub(crate) fn leave_presence(&self, channel: &str, member_id: &str) {
        let removed = {
            let mut p = self.presence.write().unwrap();
            p.get_mut(channel).and_then(|m| m.remove(member_id))
        };
        if let Some(info) = removed {
            self.relay_send(Frame::PresenceLeave {
                channel: channel.to_string(),
                id: member_id.to_string(),
            });
            self.publish(
                channel,
                "presence.left",
                serde_json::json!({ "id": member_id, "member": info }),
            );
        }
    }

    pub(crate) fn members(&self, channel: &str) -> Vec<serde_json::Value> {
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

pub(crate) fn hub() -> &'static BroadcastHub {
    static RELAY: Once = Once::new();
    let hub = HUB.get_or_init(BroadcastHub::new);
    // A worker of a cluster connects to the parent's relay the first time the hub is used.
    RELAY.call_once(|| crate::runtime::relay::start_from_env(hub));
    hub
}

fn fake_broadcast_store() -> &'static Mutex<Option<Vec<BroadcastRecord>>> {
    FAKE_BROADCAST.get_or_init(|| Mutex::new(None))
}

/// Simple wildcard matching for patterns such as `"private:order.*"` ou `"presence:room.*"`.
pub fn match_channel_pattern(pattern: &str, channel: &str) -> Option<String> {
    if let Some(prefix) = pattern.strip_suffix('*') {
        channel.strip_prefix(prefix).map(|rest| rest.to_string())
    } else if pattern == channel {
        Some(String::new())
    } else {
        None
    }
}

pub(crate) type Authorizers = Arc<RwLock<Vec<(String, RegistryKey)>>>;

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

                if let Ok(mut guard) = fake_broadcast_store().lock()
                    && let Some(records) = guard.as_mut()
                {
                    records.push(BroadcastRecord {
                        channel,
                        event,
                        data: json_data,
                    });
                    return Ok(1usize);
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

    // broadcast.subscribe_once(channel, timeout_ms?) -> envelope_table | nil (useful in tests and SSE)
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

    crate::runtime::broadcast_testing::add_test_clients(lua, &t, authorizers.clone())?;

    // broadcast.ws_handler() -> async function(ws, req) for http.serve({ ws = broadcast.ws_handler() }, ...)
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

                        // Active forwarders for this socket: channel -> (JoinHandle, Option<member_id>)
                        let mut subs: HashMap<
                            String,
                            (tokio::task::JoinHandle<()>, Option<String>),
                        > = HashMap::new();

                        const MAX_SUBS_PER_SOCKET: usize = 100;

                        loop {
                            let Ok(msg_val) = recv_fn.call_async::<Value>(ws_ud.clone()).await
                            else {
                                break;
                            };
                            let Value::String(raw) = msg_val else {
                                break; // connection closed
                            };
                            let Ok(text) = raw.to_str() else {
                                continue; // ignore non-UTF8 binary frames without leaking subs
                            };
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
                                    if !subs.contains_key(&channel)
                                        && subs.len() >= MAX_SUBS_PER_SOCKET
                                    {
                                        let err_msg = serde_json::json!({
                                            "event": "error",
                                            "channel": channel,
                                            "message": "too many subscriptions",
                                        })
                                        .to_string();
                                        let _ = send_fn
                                            .call_async::<Value>((ws_ud.clone(), err_msg))
                                            .await;
                                        continue;
                                    }
                                    let mut authorized = !channel.starts_with("private:")
                                        && !channel.starts_with("presence:");
                                    let mut presence_member: Option<(String, serde_json::Value)> =
                                        None;

                                    if !authorized {
                                        // Clone the matching authorizer function and release the
                                        // RwLock BEFORE calling into Lua (prevents deadlock if the
                                        // authorizer invokes `broadcast.authorize`).
                                        let matched: Option<(Function, String)> = {
                                            let guard = auths.read().unwrap();
                                            guard.iter().find_map(|(pat, key)| {
                                                let capture =
                                                    match_channel_pattern(pat, &channel)?;
                                                let func =
                                                    lua.registry_value::<Function>(key).ok()?;
                                                Some((func, capture))
                                            })
                                        };
                                        if let Some((func, capture)) = matched
                                            && let Ok(res) =
                                                func.call::<Value>((req.clone(), capture))
                                        {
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
                                    if channel.starts_with("presence:")
                                        && let Some((mid, info)) = presence_member
                                    {
                                        hub().join_presence(&channel, mid.clone(), info);
                                        tracked_mid = Some(mid);
                                    }

                                    let send_clone = send_fn.clone();
                                    let ws_clone = ws_ud.clone();
                                    let handle = tokio::spawn(async move {
                                        loop {
                                            match rx.recv().await {
                                                Ok(envelope) => {
                                                    if send_clone
                                                        .call_async::<Value>((
                                                            ws_clone.clone(),
                                                            envelope,
                                                        ))
                                                        .await
                                                        .is_err()
                                                    {
                                                        break;
                                                    }
                                                }
                                                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                                                    continue;
                                                }
                                                Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                                                    break;
                                                }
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
                                        && let Some((handle, mid)) = subs.remove(channel)
                                    {
                                        handle.abort();
                                        if let Some(m) = mid {
                                            hub().leave_presence(channel, &m);
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }

                        // Cleanup on disconnect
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
