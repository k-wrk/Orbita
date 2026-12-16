//! Test clients for realtime delivery: `broadcast.connect` stands in for a browser's WebSocket and
//! `broadcast.collect_sse` reads what a server-sent-events route sends, so a test can publish once
//! and assert what each user received, with no network.

use std::sync::{Arc, Mutex};

use mlua::{
    Function, Lua, LuaSerdeExt, MultiValue, Result as LuaResult, Table, UserData, UserDataMethods,
    Value,
};
use tokio::sync::Notify;

use super::broadcast::{Authorizers, hub, match_channel_pattern};

struct TestClient {
    auths: Authorizers,
    req: Table,
    received: Arc<Mutex<Vec<serde_json::Value>>>,
    arrived: Arc<Notify>,
    tasks: Mutex<Vec<(String, tokio::task::JoinHandle<()>, Option<String>)>>,
}

impl TestClient {
    /// Runs the channel's authorizer with this client's request. `Ok(None)` means refused; the
    /// inner option is the presence member the authorizer returned.
    fn authorize(
        &self,
        lua: &Lua,
        channel: &str,
    ) -> LuaResult<Option<Option<(String, serde_json::Value)>>> {
        if !channel.starts_with("private:") && !channel.starts_with("presence:") {
            return Ok(Some(None));
        }
        let matched = {
            let guard = self.auths.read().unwrap();
            guard.iter().find_map(|(pat, key)| {
                let capture = match_channel_pattern(pat, channel)?;
                Some((lua.registry_value::<Function>(key).ok()?, capture))
            })
        };
        let Some((func, capture)) = matched else {
            return Ok(None);
        };
        Ok(match func.call::<Value>((self.req.clone(), capture))? {
            Value::Boolean(false) | Value::Nil => None,
            Value::Boolean(true) => Some(None),
            other => {
                let info = serde_json::to_value(&other).unwrap_or(serde_json::Value::Null);
                let id = info
                    .get("id")
                    .map(|v| v.to_string().trim_matches('"').to_string())
                    .unwrap_or_else(|| "anon".into());
                Some(Some((id, info)))
            }
        })
    }
}

impl UserData for TestClient {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        // client:subscribe(channel) -> true | false, "unauthorized"
        methods.add_method("subscribe", |lua, this, channel: String| {
            let Some(member) = this.authorize(lua, &channel)? else {
                return Ok((false, Some("unauthorized".to_string())));
            };
            let mut tasks = this.tasks.lock().unwrap();
            if let Some(i) = tasks.iter().position(|(c, _, _)| c == &channel) {
                let (_, handle, mid) = tasks.remove(i);
                handle.abort();
                if let Some(mid) = mid {
                    hub().leave_presence(&channel, &mid);
                }
            }
            let mut rx = hub().subscribe(&channel);
            let mut tracked = None;
            if channel.starts_with("presence:")
                && let Some((mid, info)) = member
            {
                hub().join_presence(&channel, mid.clone(), info);
                tracked = Some(mid);
            }
            let (received, arrived) = (this.received.clone(), this.arrived.clone());
            let handle = tokio::spawn(async move {
                loop {
                    match rx.recv().await {
                        Ok(text) => {
                            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
                                received.lock().unwrap().push(v);
                                arrived.notify_waiters();
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(_) => break,
                    }
                }
            });
            tasks.push((channel, handle, tracked));
            Ok((true, None))
        });

        // client:received(channel?) -> list of { channel, event, data }
        methods.add_method("received", |lua, this, channel: Option<String>| {
            let out = lua.create_table()?;
            let mut n = 0;
            for env in this.received.lock().unwrap().iter() {
                if channel
                    .as_deref()
                    .is_some_and(|c| env.get("channel").and_then(|v| v.as_str()) != Some(c))
                {
                    continue;
                }
                n += 1;
                out.set(n, lua.to_value(env)?)?;
            }
            Ok(out)
        });

        // client:wait(count, timeout_ms?) -> bool: at least `count` messages have arrived
        methods.add_async_method(
            "wait",
            |_, this, (count, ms): (usize, Option<u64>)| async move {
                let deadline = tokio::time::Instant::now()
                    + std::time::Duration::from_millis(ms.unwrap_or(1000));
                loop {
                    let notified = this.arrived.notified();
                    tokio::pin!(notified);
                    notified.as_mut().enable();
                    if this.received.lock().unwrap().len() >= count {
                        return Ok(true);
                    }
                    if tokio::time::timeout_at(deadline, notified).await.is_err() {
                        return Ok(this.received.lock().unwrap().len() >= count);
                    }
                }
            },
        );

        // client:close(): stop listening and leave the presence channels
        methods.add_method("close", |_, this, ()| {
            for (channel, handle, mid) in this.tasks.lock().unwrap().drain(..) {
                handle.abort();
                if let Some(mid) = mid {
                    hub().leave_presence(&channel, &mid);
                }
            }
            Ok(())
        });
    }
}

pub(super) fn add_test_clients(lua: &Lua, t: &Table, auths: Authorizers) -> LuaResult<()> {
    // broadcast.connect(opts?) -> client. `opts` is the request the authorizers see: `user`,
    // `headers`, `cookies`, `query_string`...
    t.set(
        "connect",
        lua.create_function(move |lua, opts: Option<Table>| {
            let req = lua.create_table()?;
            req.set("path", "/ws")?;
            req.set("query_string", "")?;
            req.set("remote_addr", "127.0.0.1")?;
            req.set("headers", lua.create_table()?)?;
            req.set("cookies", lua.create_table()?)?;
            if let Some(o) = opts {
                for pair in o.pairs::<Value, Value>() {
                    let (k, v) = pair?;
                    req.set(k, v)?;
                }
            }
            lua.create_userdata(TestClient {
                auths: auths.clone(),
                req,
                received: Arc::new(Mutex::new(Vec::new())),
                arrived: Arc::new(Notify::new()),
                tasks: Mutex::new(Vec::new()),
            })
        })?,
    )?;

    // broadcast.collect_sse(response, { max = 10, timeout_ms = 1000 }) -> list of what the route
    // emitted, stopping at `max` items or the timeout.
    t.set(
        "collect_sse",
        lua.create_async_function(|lua, (resp, opts): (Table, Option<Table>)| async move {
            let producer = resp.get::<Function>("__orb_sse_stream").map_err(|_| {
                mlua::Error::RuntimeError(
                    "broadcast.collect_sse expects the response of an SSE route".into(),
                )
            })?;
            let max = opts
                .as_ref()
                .and_then(|o| o.get::<usize>("max").ok())
                .unwrap_or(10);
            let ms = opts
                .as_ref()
                .and_then(|o| o.get::<u64>("timeout_ms").ok())
                .unwrap_or(1000);
            let items = lua.create_table()?;
            let sink = items.clone();
            let emit = lua.create_function(move |_, item: Value| {
                let n = sink.raw_len() + 1;
                if n > max {
                    return Ok(false);
                }
                sink.raw_set(n, item)?;
                Ok(n < max)
            })?;
            let _ = tokio::time::timeout(
                std::time::Duration::from_millis(ms),
                producer.call_async::<MultiValue>(emit),
            )
            .await;
            Ok(items)
        })?,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::permissions::Permissions;
    use crate::runtime::OrbRuntime;

    #[tokio::test]
    async fn two_clients_receive_one_publish_and_a_private_channel_checks_the_user() {
        let rt = OrbRuntime::new(
            std::path::PathBuf::from("."),
            Permissions::default(),
            None,
            Vec::new(),
        )
        .unwrap();
        rt.eval_source(
            r##"
            local broadcast = require("ob:broadcast")
            local router = require("ob:router")

            broadcast.authorize("private:orders.*", function(req, id)
                return req.user ~= nil and tostring(req.user.id) == id
            end)

            local ana = broadcast.connect({ user = { id = 1 } })
            local bia = broadcast.connect({ user = { id = 2 } })
            assert(ana:subscribe("room.t1"))
            assert(bia:subscribe("room.t1"))

            broadcast.to("room.t1", "message", { text = "hello" })
            assert(ana:wait(1) and bia:wait(1), "both clients receive the one publish")
            assert(ana:received()[1].data.text == "hello")
            assert(bia:received("room.t1")[1].event == "message")
            assert(#bia:received("other") == 0)

            -- Authorization is the app's own function, with the connecting user.
            assert(ana:subscribe("private:orders.1"))
            local ok, why = bia:subscribe("private:orders.1")
            assert(ok == false and why == "unauthorized")
            local anon = broadcast.connect()
            assert(anon:subscribe("private:orders.1") == false)

            broadcast.to("private:orders.1", "paid", { total = 5 })
            assert(ana:wait(2))
            assert(not bia:wait(2, 50), "the refused client got nothing")

            ana:close(); bia:close(); anon:close()

            -- An SSE route is read without a network.
            local app = router.new():get("/stream", function(ctx)
                return ctx:sse(function(emit)
                    emit({ event = "hello", data = "a" })
                    emit({ data = "b" })
                    emit({ data = "c" })
                end)
            end)
            local resp = app:handle({ method = "GET", path = "/stream", query = {} })
            local items = broadcast.collect_sse(resp, { max = 2 })
            assert(#items == 2 and items[1].event == "hello" and items[2].data == "b")
        "##,
            "@broadcast_clients",
        )
        .await
        .unwrap();
    }
}
