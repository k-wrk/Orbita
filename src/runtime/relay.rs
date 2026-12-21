//! The relay that lets `ob:broadcast` cross workers.
//!
//! With `workers > 1` every worker is a process with its own memory, so a channel, its subscribers and its presence
//! list belong to one worker. The parent process, which already supervises the workers, is the meeting point: each
//! worker keeps one TCP connection to it on the loopback interface, sends what it publishes, and delivers what the
//! parent forwards from the others. The parent also owns the presence list, so a worker that starts later is told who
//! is present, and a worker that dies takes its members off the list.
//!
//! The wire format is one JSON frame per line. The first line a worker sends proves it knows the token the parent put
//! in its environment; nothing else is read from a connection that does not.

use std::collections::HashMap;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

use crate::runtime::broadcast::BroadcastHub;

/// `host:port` of the parent's relay, set in the environment of each worker.
pub const ENV_ADDR: &str = "ORBITA_RELAY";
/// What a worker must say first.
pub const ENV_TOKEN: &str = "ORBITA_RELAY_TOKEN";

/// One line on the wire.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "t")]
pub enum Frame {
    /// First frame of a worker.
    #[serde(rename = "hello")]
    Hello { token: String },
    /// A message published in a worker, for the subscribers of every other worker.
    #[serde(rename = "msg")]
    Msg {
        channel: String,
        event: String,
        data: serde_json::Value,
    },
    /// A presence member joined.
    #[serde(rename = "pj")]
    PresenceJoin {
        channel: String,
        id: String,
        info: serde_json::Value,
    },
    /// A presence member left.
    #[serde(rename = "pl")]
    PresenceLeave { channel: String, id: String },
}

/// A token nobody outside the process tree should guess: random keys of the standard library's hasher (seeded by the
/// operating system), the process id and the clock, run through SHA-256.
pub fn new_token() -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    for round in 0u64..4 {
        let mut h = RandomState::new().build_hasher();
        h.write_u64(round);
        h.write_u32(std::process::id());
        hasher.update(h.finish().to_le_bytes());
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    hasher.update(nanos.to_le_bytes());
    hex::encode(&hasher.finalize()[..16])
}

// ---- the parent -------------------------------------------------------------------------------

type ConnId = u64;

#[derive(Default)]
struct State {
    next: ConnId,
    conns: HashMap<ConnId, tokio::sync::mpsc::Sender<Frame>>,
    /// channel -> member id -> (info, the connection it joined through)
    presence: HashMap<String, HashMap<String, (serde_json::Value, ConnId)>>,
}

impl State {
    fn forward(&self, from: ConnId, frame: &Frame) {
        for (id, tx) in &self.conns {
            if *id != from {
                let _ = tx.try_send(frame.clone());
            }
        }
    }

    fn handle(&mut self, from: ConnId, frame: Frame) {
        match &frame {
            Frame::Msg { .. } => {}
            Frame::PresenceJoin { channel, id, info } => {
                self.presence
                    .entry(channel.clone())
                    .or_default()
                    .insert(id.clone(), (info.clone(), from));
            }
            Frame::PresenceLeave { channel, id } => {
                if let Some(members) = self.presence.get_mut(channel) {
                    members.remove(id);
                    if members.is_empty() {
                        self.presence.remove(channel);
                    }
                }
            }
            Frame::Hello { .. } => return,
        }
        self.forward(from, &frame);
    }

    /// A connection ended: its members leave, and the others are told.
    fn drop_connection(&mut self, conn: ConnId) {
        self.conns.remove(&conn);
        let mut gone: Vec<(String, String, serde_json::Value)> = Vec::new();
        for (channel, members) in &mut self.presence {
            members.retain(|id, (info, origin)| {
                if *origin == conn {
                    gone.push((channel.clone(), id.clone(), info.clone()));
                    false
                } else {
                    true
                }
            });
        }
        self.presence.retain(|_, members| !members.is_empty());
        for (channel, id, info) in gone {
            let leave = Frame::PresenceLeave {
                channel: channel.clone(),
                id: id.clone(),
            };
            let said = Frame::Msg {
                channel,
                event: "presence.left".to_string(),
                data: serde_json::json!({ "id": id, "member": info }),
            };
            self.forward(conn, &leave);
            self.forward(conn, &said);
        }
    }
}

/// Binds the relay on the loopback interface and returns it with the address workers must use.
pub async fn bind() -> std::io::Result<(TcpListener, String)> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let addr = listener.local_addr()?.to_string();
    Ok((listener, addr))
}

const MAX_RELAY_CONNS: usize = 128;
const MAX_RELAY_FRAME_BYTES: u64 = 4 * 1024 * 1024;

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Accepts workers until the task is dropped.
pub async fn serve(listener: TcpListener, token: String) {
    let state = Arc::new(Mutex::new(State::default()));
    let permits = Arc::new(tokio::sync::Semaphore::new(MAX_RELAY_CONNS));
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            continue;
        };
        let Ok(permit) = permits.clone().try_acquire_owned() else {
            drop(stream);
            continue;
        };
        let state = state.clone();
        let token = token.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let _ = connection(stream, state, token).await;
        });
    }
}

async fn connection(
    stream: TcpStream,
    state: Arc<Mutex<State>>,
    token: String,
) -> std::io::Result<()> {
    let (read, mut write) = stream.into_split();
    let mut reader = BufReader::new(read);

    // The first line is read with a small limit and timeout, and must carry the token.
    let mut first = String::new();
    let read_hello = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        (&mut reader).take(512).read_line(&mut first),
    )
    .await;
    match read_hello {
        Ok(Ok(n)) if n > 0 => {}
        _ => return Ok(()),
    }
    match serde_json::from_str::<Frame>(first.trim()) {
        Ok(Frame::Hello { token: given }) if ct_eq(given.as_bytes(), token.as_bytes()) => {}
        _ => return Ok(()),
    }

    let (tx, mut rx) = tokio::sync::mpsc::channel::<Frame>(512);
    let conn = {
        let mut s = state.lock().unwrap();
        s.next += 1;
        let conn = s.next;
        for (channel, members) in &s.presence {
            for (id, (info, _)) in members {
                let _ = tx.try_send(Frame::PresenceJoin {
                    channel: channel.clone(),
                    id: id.clone(),
                    info: info.clone(),
                });
            }
        }
        s.conns.insert(conn, tx);
        conn
    };

    let writer = tokio::spawn(async move {
        while let Some(frame) = rx.recv().await {
            let Ok(mut line) = serde_json::to_string(&frame) else {
                continue;
            };
            line.push('\n');
            if write.write_all(line.as_bytes()).await.is_err() {
                break;
            }
        }
    });

    let mut line = String::new();
    loop {
        line.clear();
        let n = (&mut reader)
            .take(MAX_RELAY_FRAME_BYTES)
            .read_line(&mut line)
            .await?;
        if n == 0 {
            break;
        }
        if let Ok(frame) = serde_json::from_str::<Frame>(line.trim()) {
            state.lock().unwrap().handle(conn, frame);
        }
    }
    state.lock().unwrap().drop_connection(conn);
    writer.abort();
    Ok(())
}

// ---- a worker ---------------------------------------------------------------------------------

/// Connects the hub of this process to the parent's relay when the environment names one. Does nothing otherwise.
pub(crate) fn start_from_env(hub: &'static BroadcastHub) {
    let (Ok(addr), Ok(token)) = (std::env::var(ENV_ADDR), std::env::var(ENV_TOKEN)) else {
        return;
    };
    start(hub, addr, token);
}

/// Connects `hub` to the relay at `addr` from a thread of its own, so it works whatever runtime the caller is in.
pub(crate) fn start(hub: &'static BroadcastHub, addr: String, token: String) {
    let (tx, rx) = unbounded_channel::<Frame>();
    if !hub.attach_relay(tx) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("ob-relay".to_string())
        .spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            rt.block_on(client(hub, addr, token, rx));
        });
    if let Err(e) = spawned {
        eprintln!("ob: the broadcast relay could not start: {e}");
    }
}

async fn client(
    hub: &'static BroadcastHub,
    addr: String,
    token: String,
    mut outbound: UnboundedReceiver<Frame>,
) {
    let mut wait = Duration::from_millis(100);
    loop {
        match TcpStream::connect(&addr).await {
            Ok(stream) => {
                wait = Duration::from_millis(100);
                session(hub, stream, &token, &mut outbound).await;
            }
            Err(_) => {
                tokio::time::sleep(wait).await;
                wait = (wait * 2).min(Duration::from_secs(2));
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn session(
    hub: &'static BroadcastHub,
    stream: TcpStream,
    token: &str,
    outbound: &mut UnboundedReceiver<Frame>,
) {
    let (read, mut write) = stream.into_split();
    let mut reader = BufReader::new(read);
    let hello = Frame::Hello {
        token: token.to_string(),
    };
    let Ok(mut line) = serde_json::to_string(&hello) else {
        return;
    };
    line.push('\n');
    if write.write_all(line.as_bytes()).await.is_err() {
        return;
    }
    let mut incoming = String::new();
    loop {
        tokio::select! {
            frame = outbound.recv() => {
                let Some(frame) = frame else { return };
                let Ok(mut line) = serde_json::to_string(&frame) else { continue };
                line.push('\n');
                if write.write_all(line.as_bytes()).await.is_err() {
                    return;
                }
            }
            read = reader.read_line(&mut incoming) => {
                match read {
                    Ok(0) | Err(_) => return,
                    Ok(_) => {
                        if let Ok(frame) = serde_json::from_str::<Frame>(incoming.trim()) {
                            hub.apply_remote(frame);
                        }
                        incoming.clear();
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaked() -> &'static BroadcastHub {
        Box::leak(Box::new(BroadcastHub::new()))
    }

    async fn relay_with(token: &str) -> String {
        let (listener, addr) = bind().await.unwrap();
        tokio::spawn(serve(listener, token.to_string()));
        addr
    }

    async fn settle() {
        tokio::time::sleep(Duration::from_millis(300)).await;
    }

    #[tokio::test]
    async fn a_message_published_in_one_worker_reaches_the_subscribers_of_the_other() {
        let addr = relay_with("t").await;
        let (a, b) = (leaked(), leaked());
        start(a, addr.clone(), "t".into());
        start(b, addr, "t".into());
        let mut on_b = b.subscribe("room");
        let mut on_a = a.subscribe("room");
        settle().await;
        a.publish("room", "hello", serde_json::json!({ "n": 1 }));
        let got = tokio::time::timeout(Duration::from_secs(2), on_b.recv())
            .await
            .expect("worker b got nothing")
            .unwrap();
        assert!(got.contains("\"hello\""), "{got}");
        // The publisher's own subscribers get it once, from the local delivery.
        let own = on_a.recv().await.unwrap();
        assert!(own.contains("\"hello\""));
        assert!(
            tokio::time::timeout(Duration::from_millis(300), on_a.recv())
                .await
                .is_err(),
            "the message came back to its publisher"
        );
    }

    #[tokio::test]
    async fn messages_keep_the_order_they_were_published_in() {
        let addr = relay_with("t").await;
        let (a, b) = (leaked(), leaked());
        start(a, addr.clone(), "t".into());
        start(b, addr, "t".into());
        let mut on_b = b.subscribe("seq");
        settle().await;
        for n in 0..200 {
            a.publish("seq", "n", serde_json::json!(n));
        }
        for n in 0..200 {
            let got = tokio::time::timeout(Duration::from_secs(2), on_b.recv())
                .await
                .unwrap()
                .unwrap();
            let v: serde_json::Value = serde_json::from_str(&got).unwrap();
            assert_eq!(v["data"], n);
        }
    }

    #[tokio::test]
    async fn presence_is_shared_and_a_worker_that_goes_away_takes_its_members_with_it() {
        let addr = relay_with("t").await;
        let (a, b) = (leaked(), leaked());
        start(a, addr.clone(), "t".into());
        start(b, addr.clone(), "t".into());
        let mut on_b = b.subscribe("presence:room");
        settle().await;
        a.join_presence(
            "presence:room",
            "u1".into(),
            serde_json::json!({ "name": "Ana" }),
        );
        settle().await;
        assert_eq!(b.members("presence:room").len(), 1);
        let joined = on_b.recv().await.unwrap();
        assert!(joined.contains("presence.joined"), "{joined}");

        // A worker that starts later is told who is already there.
        let c = leaked();
        start(c, addr, "t".into());
        settle().await;
        assert_eq!(c.members("presence:room").len(), 1);

        a.leave_presence("presence:room", "u1");
        settle().await;
        assert!(b.members("presence:room").is_empty());
        assert!(c.members("presence:room").is_empty());
    }

    #[tokio::test]
    async fn a_connection_without_the_token_is_ignored() {
        let addr = relay_with("secret").await;
        let (a, b) = (leaked(), leaked());
        start(a, addr.clone(), "secret".into());
        start(b, addr, "wrong".into());
        let mut on_a = a.subscribe("x");
        settle().await;
        b.publish("x", "e", serde_json::json!(1));
        assert!(
            tokio::time::timeout(Duration::from_millis(500), on_a.recv())
                .await
                .is_err(),
            "a worker with the wrong token got through"
        );
    }

    #[tokio::test]
    async fn a_worker_that_dies_takes_its_members_off_the_list_and_the_others_hear_it() {
        let addr = relay_with("t").await;
        let b = leaked();
        start(b, addr.clone(), "t".into());
        let mut on_b = b.subscribe("presence:room");
        settle().await;

        // A stand-in for a worker: it says hello, announces a member and then disappears.
        let mut raw = TcpStream::connect(&addr).await.unwrap();
        let frames = [
            Frame::Hello { token: "t".into() },
            Frame::PresenceJoin {
                channel: "presence:room".into(),
                id: "ghost".into(),
                info: serde_json::json!({ "name": "Gus" }),
            },
        ];
        for f in frames {
            let mut line = serde_json::to_string(&f).unwrap();
            line.push('\n');
            raw.write_all(line.as_bytes()).await.unwrap();
        }
        settle().await;
        assert_eq!(b.members("presence:room").len(), 1);
        drop(raw);
        settle().await;
        assert!(b.members("presence:room").is_empty(), "the member stayed");
        let heard = tokio::time::timeout(Duration::from_secs(2), on_b.recv())
            .await
            .expect("nobody was told")
            .unwrap();
        assert!(
            heard.contains("presence.left") && heard.contains("ghost"),
            "{heard}"
        );
    }

    #[test]
    fn tokens_differ_and_are_long_enough() {
        let (a, b) = (new_token(), new_token());
        assert_ne!(a, b);
        assert_eq!(a.len(), 32);
    }
}
