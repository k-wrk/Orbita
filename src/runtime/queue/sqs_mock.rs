//! A small in-process stand-in for SQS's JSON protocol, for the driver's tests.
//!
//! It checks that every request is signed, and implements the operations the driver uses with
//! SQS's visibility-timeout and receive-count behaviour.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde_json::{Value as Json, json};

struct Msg {
    id: String,
    body: String,
    visible_at: Instant,
    receives: u32,
    handle: String,
}

#[derive(Default)]
struct State {
    queues: HashMap<String, Vec<Msg>>,
}

pub struct MockSqs {
    pub endpoint: String,
}

fn uid() -> String {
    crate::runtime::request_id::generate()
}

impl MockSqs {
    pub fn start() -> MockSqs {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the mock");
        let port = listener.local_addr().unwrap().port();
        let state = Arc::new(Mutex::new(State::default()));
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let state = state.clone();
                std::thread::spawn(move || serve(stream, state, port));
            }
        });
        MockSqs {
            endpoint: format!("http://127.0.0.1:{port}"),
        }
    }
}

fn serve(mut stream: TcpStream, state: Arc<Mutex<State>>, port: u16) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    let (head, mut body) = loop {
        let n = match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(n) => n,
        };
        buf.extend_from_slice(&chunk[..n]);
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..i]).to_string();
            break (head, buf[i + 4..].to_vec());
        }
    };
    let header = |name: &str| -> Option<String> {
        head.lines().skip(1).find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case(name).then(|| v.trim().to_string())
        })
    };
    let length: usize = header("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    while body.len() < length {
        let n = match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(n) => n,
        };
        body.extend_from_slice(&chunk[..n]);
    }
    let auth = header("authorization").unwrap_or_default();
    let target = header("x-amz-target").unwrap_or_default();
    let request: Json = serde_json::from_slice(&body).unwrap_or(Json::Null);

    let (status, reply) = if !auth.starts_with("AWS4-HMAC-SHA256 Credential=")
        || !auth.contains("/sqs/aws4_request")
        || !auth.contains("x-amz-target")
    {
        (
            403,
            json!({ "__type": "InvalidSignature", "message": "request is not signed for sqs" }),
        )
    } else {
        let mut st = state.lock().unwrap();
        handle(
            &mut st,
            target.trim_start_matches("AmazonSQS."),
            &request,
            port,
        )
    };
    let text = reply.to_string();
    let _ = write!(
        stream,
        "HTTP/1.1 {status} X\r\nContent-Type: application/x-amz-json-1.0\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
        text.len()
    );
}

fn name_of(url: &str) -> String {
    url.rsplit('/').next().unwrap_or_default().to_string()
}

fn handle(st: &mut State, op: &str, req: &Json, port: u16) -> (u16, Json) {
    let url_of = |name: &str| format!("http://127.0.0.1:{port}/000000000000/{name}");
    let missing = || {
        (
            400,
            json!({ "__type": "com.amazonaws.sqs#QueueDoesNotExist", "message": "no such queue" }),
        )
    };
    match op {
        "GetQueueUrl" => {
            let name = req["QueueName"].as_str().unwrap_or_default();
            if st.queues.contains_key(name) {
                (200, json!({ "QueueUrl": url_of(name) }))
            } else {
                missing()
            }
        }
        "CreateQueue" => {
            let name = req["QueueName"].as_str().unwrap_or_default().to_string();
            st.queues.entry(name.clone()).or_default();
            (200, json!({ "QueueUrl": url_of(&name) }))
        }
        _ => {
            let name = name_of(req["QueueUrl"].as_str().unwrap_or_default());
            let Some(q) = st.queues.get_mut(&name) else {
                return missing();
            };
            let now = Instant::now();
            match op {
                "SendMessage" => {
                    let delay = req["DelaySeconds"].as_u64().unwrap_or(0);
                    if delay > 900 {
                        return (
                            400,
                            json!({ "__type": "InvalidParameterValue", "message": "DelaySeconds must be 0..900" }),
                        );
                    }
                    let id = uid();
                    q.push(Msg {
                        id: id.clone(),
                        body: req["MessageBody"].as_str().unwrap_or_default().to_string(),
                        visible_at: now + std::time::Duration::from_secs(delay),
                        receives: 0,
                        handle: String::new(),
                    });
                    (200, json!({ "MessageId": id }))
                }
                "ReceiveMessage" => {
                    let max = req["MaxNumberOfMessages"].as_u64().unwrap_or(1).min(10) as usize;
                    let vt = req["VisibilityTimeout"].as_u64().unwrap_or(30);
                    let mut out = Vec::new();
                    for m in q.iter_mut().filter(|m| m.visible_at <= now).take(max) {
                        m.receives += 1;
                        m.handle = uid();
                        m.visible_at = now + std::time::Duration::from_secs(vt);
                        out.push(json!({
                            "MessageId": m.id, "ReceiptHandle": m.handle, "Body": m.body,
                            "Attributes": { "ApproximateReceiveCount": m.receives.to_string() },
                        }));
                    }
                    (200, json!({ "Messages": out }))
                }
                "DeleteMessage" => {
                    let h = req["ReceiptHandle"].as_str().unwrap_or_default();
                    q.retain(|m| m.handle != h);
                    (200, json!({}))
                }
                "ChangeMessageVisibility" => {
                    let h = req["ReceiptHandle"].as_str().unwrap_or_default();
                    let vt = req["VisibilityTimeout"].as_u64().unwrap_or(0);
                    if vt > 43_200 {
                        return (
                            400,
                            json!({ "__type": "InvalidParameterValue", "message": "too long" }),
                        );
                    }
                    for m in q.iter_mut().filter(|m| m.handle == h) {
                        m.visible_at = now + std::time::Duration::from_secs(vt);
                    }
                    (200, json!({}))
                }
                "PurgeQueue" => {
                    q.clear();
                    (200, json!({}))
                }
                "GetQueueAttributes" => {
                    let visible = q.iter().filter(|m| m.visible_at <= now).count();
                    let hidden = q.len() - visible;
                    (
                        200,
                        json!({ "Attributes": {
                            "ApproximateNumberOfMessages": visible.to_string(),
                            "ApproximateNumberOfMessagesNotVisible": hidden.to_string(),
                            "ApproximateNumberOfMessagesDelayed": "0",
                        }}),
                    )
                }
                other => (
                    400,
                    json!({ "__type": "UnknownOperation", "message": other }),
                ),
            }
        }
    }
}
