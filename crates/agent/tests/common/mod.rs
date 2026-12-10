//! A tiny HTTP/1.1 mock server for tests: one task per connection, close-delimited bodies.
#![allow(dead_code)]

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use littleguy_core::config::ModelProfile;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[derive(Debug, Clone)]
pub struct Req {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Req {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

pub type Handler =
    Arc<dyn Fn(Req, TcpStream) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

pub struct Mock {
    pub port: u16,
    pub requests: Arc<Mutex<Vec<Req>>>,
    pub connections: Arc<AtomicUsize>,
}

impl Mock {
    pub async fn start<F, Fut>(f: F) -> Mock
    where
        F: Fn(Req, TcpStream) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let connections = Arc::new(AtomicUsize::new(0));
        let handler: Handler = Arc::new(move |r, s| Box::pin(f(r, s)));
        let (reqs, conns) = (requests.clone(), connections.clone());
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                conns.fetch_add(1, Ordering::SeqCst);
                let _ = sock.set_nodelay(true);
                let (h, reqs) = (handler.clone(), reqs.clone());
                tokio::spawn(async move {
                    if let Some(req) = read_request(&mut sock).await {
                        reqs.lock().unwrap().push(req.clone());
                        h(req, sock).await;
                    }
                });
            }
        });
        Mock {
            port,
            requests,
            connections,
        }
    }

    pub fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}/v1", self.port)
    }

    pub fn profile(&self) -> ModelProfile {
        profile(&self.base_url())
    }
}

pub fn profile(base_url: &str) -> ModelProfile {
    ModelProfile {
        id: "mock".into(),
        base_url: base_url.into(),
        model: "mock-model".into(),
        credential_ref: None,
        context_tokens: 4096,
        max_output_tokens: 256,
        temperature: 0.2,
        timeout_secs: 20,
        supports_tools: false,
        supports_streaming: true,
        allow_http: false,
        supports_images: false,
    }
}

async fn read_request(sock: &mut TcpStream) -> Option<Req> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let head_end = loop {
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break p;
        }
        let n = sock.read(&mut tmp).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let method = first.next()?.to_string();
    let path = first.next()?.to_string();
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| {
            l.split_once(':')
                .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        })
        .collect();
    let len: usize = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(0);
    let mut body = buf[head_end + 4..].to_vec();
    while body.len() < len {
        let n = sock.read(&mut tmp).await.ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&tmp[..n]);
    }
    Some(Req {
        method,
        path,
        headers,
        body: String::from_utf8_lossy(&body).to_string(),
    })
}

pub async fn respond(sock: &mut TcpStream, status: &str, headers: &[(&str, &str)], body: &str) {
    let mut s = format!(
        "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (k, v) in headers {
        s.push_str(&format!("{k}: {v}\r\n"));
    }
    s.push_str("\r\n");
    s.push_str(body);
    let _ = sock.write_all(s.as_bytes()).await;
    let _ = sock.shutdown().await;
}

pub async fn sse_headers(sock: &mut TcpStream) {
    let _ = sock
        .write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
        )
        .await;
}

/// Write bytes in tiny slices with a pause between them.
pub async fn dribble(sock: &mut TcpStream, bytes: &[u8], slice: usize, pause_ms: u64) {
    for c in bytes.chunks(slice) {
        if sock.write_all(c).await.is_err() {
            return;
        }
        let _ = sock.flush().await;
        if pause_ms > 0 {
            tokio::time::sleep(Duration::from_millis(pause_ms)).await;
        }
    }
}

pub fn chunk_json(content: &str) -> String {
    format!(
        "data: {}\n\n",
        serde_json::json!({"choices":[{"delta":{"content":content}}]})
    )
}

pub const FINISH_AND_DONE: &str = "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: {\"choices\":[],\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":3,\"total_tokens\":10}}\n\ndata: [DONE]\n\n";

/// One SSE body in which the model asks for tools. Each call is (id, name, arguments).
pub fn sse_tool_calls(calls: &[(&str, &str, &str)]) -> String {
    let mut out = String::new();
    for (i, (id, name, args)) in calls.iter().enumerate() {
        // The name and id first, then the arguments in two pieces, as real servers do.
        out.push_str(&format!(
            "data: {}\n\n",
            serde_json::json!({"choices":[{"delta":{"tool_calls":[{"index":i,"id":id,"type":"function","function":{"name":name,"arguments":""}}]}}]})
        ));
        let mid = args.len() / 2;
        let mid = (0..=mid).rev().find(|m| args.is_char_boundary(*m)).unwrap();
        for part in [&args[..mid], &args[mid..]] {
            out.push_str(&format!(
                "data: {}\n\n",
                serde_json::json!({"choices":[{"delta":{"tool_calls":[{"index":i,"function":{"arguments":part}}]}}]})
            ));
        }
    }
    out.push_str(
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\ndata: [DONE]\n\n",
    );
    out
}

/// One SSE body with a plain text answer.
pub fn sse_text(text: &str) -> String {
    format!("{}{}", chunk_json(text), FINISH_AND_DONE)
}

/// Send a whole SSE body.
pub async fn send_sse(sock: &mut TcpStream, body: &str) {
    sse_headers(sock).await;
    let _ = sock.write_all(body.as_bytes()).await;
    let _ = sock.shutdown().await;
}

/// The `messages` array of a recorded request body.
pub fn messages_of(req: &Req) -> Vec<serde_json::Value> {
    let v: serde_json::Value = serde_json::from_str(&req.body).unwrap();
    v["messages"].as_array().cloned().unwrap_or_default()
}

/// How many tool-role messages a recorded request carries.
pub fn tool_messages(req: &Req) -> usize {
    messages_of(req)
        .iter()
        .filter(|m| m["role"] == "tool")
        .count()
}
