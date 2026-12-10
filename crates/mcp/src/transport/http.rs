//! Streamable HTTP transport: every message is a POST; the answer comes back
//! as one JSON body or as a server-sent-events stream on that POST.
//!
//! Little Guy does not open the optional GET stream for unprompted server
//! messages: it would hold a connection open while idle. Notifications that
//! arrive inside a POST's event stream (such as `tools/list_changed`) are
//! handled.

use std::sync::Mutex;
use std::time::Duration;

use littleguy_agent::SseParser;
use reqwest::header::{HeaderMap, HeaderValue, ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use serde_json::Value;
use url::Url;

use super::{EventSink, ServerEvent};
use crate::auth::Credentials;
use crate::error::{clean_server_text, net_error, McpError};
use crate::protocol::{self, Incoming};

/// Largest JSON body or event stream read for one message.
const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;
const SESSION_HEADER: &str = "mcp-session-id";
const VERSION_HEADER: &str = "mcp-protocol-version";

pub(crate) struct HttpTransport {
    http: reqwest::Client,
    url: Url,
    session: Mutex<Option<String>>,
    version: Mutex<Option<String>>,
    creds: Credentials,
    events: EventSink,
    rt: tokio::runtime::Handle,
}

/// The HTTP client for MCP traffic: TLS verified (native-tls), redirects only
/// within the same origin, short connect timeout, no cookies.
pub(crate) fn client(connect_timeout: Duration) -> Result<reqwest::Client, McpError> {
    let policy = reqwest::redirect::Policy::custom(|attempt| {
        let first = attempt.previous().first().map(Url::origin);
        if attempt.previous().len() > 5 {
            attempt.stop()
        } else if first.as_ref() == Some(&attempt.url().origin()) {
            attempt.follow()
        } else {
            attempt.stop()
        }
    });
    reqwest::Client::builder()
        .connect_timeout(connect_timeout)
        .redirect(policy)
        .user_agent(concat!("LittleGuy/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(net_error)
}

/// `https://`, or `http://` to the local machine only (mock servers, local
/// gateways): the same rule core's config applies to MCP URLs.
pub(crate) fn url_allowed(u: &Url) -> bool {
    let scheme_ok = match u.scheme() {
        "https" => u.host().is_some(),
        "http" => is_loopback(u),
        _ => false,
    };
    scheme_ok && u.username().is_empty() && u.password().is_none()
}

pub(crate) fn is_loopback(u: &Url) -> bool {
    match u.host() {
        Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

impl HttpTransport {
    pub(crate) fn new(
        url: &str,
        creds: Credentials,
        events: EventSink,
        connect_timeout: Duration,
        rt: tokio::runtime::Handle,
    ) -> Result<Self, McpError> {
        let url =
            Url::parse(url).map_err(|_| McpError::Config("the server URL is not valid".into()))?;
        if !url_allowed(&url) {
            return Err(McpError::Config(
                "MCP servers must use https:// (plain http only to this computer)".into(),
            ));
        }
        Ok(Self {
            http: client(connect_timeout)?,
            url,
            session: Mutex::new(None),
            version: Mutex::new(None),
            creds,
            events,
            rt,
        })
    }

    pub(crate) fn set_protocol_version(&self, v: &str) {
        *self.version.lock().unwrap() = Some(v.to_string());
    }

    fn headers(&self) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        h.insert(
            ACCEPT,
            HeaderValue::from_static("application/json, text/event-stream"),
        );
        if let Some(s) = self.session.lock().unwrap().as_deref() {
            if let Ok(v) = HeaderValue::from_str(s) {
                h.insert(SESSION_HEADER, v);
            }
        }
        if let Some(v) = self.version.lock().unwrap().as_deref() {
            if protocol::sends_version_header(v) {
                if let Ok(v) = HeaderValue::from_str(v) {
                    h.insert(VERSION_HEADER, v);
                }
            }
        }
        h
    }

    /// POST one message, refreshing the token once on a 401.
    async fn post(&self, body: &Value) -> Result<reqwest::Response, McpError> {
        let text = body.to_string();
        let mut refreshed = false;
        loop {
            let mut headers = self.headers();
            if let Some(token) = self.creds.bearer().await? {
                let mut v = HeaderValue::from_str(&format!("Bearer {}", token.expose()))
                    .map_err(|_| McpError::Auth("the stored token is not a valid header".into()))?;
                v.set_sensitive(true);
                headers.insert(AUTHORIZATION, v);
            }
            let had_session = self.session.lock().unwrap().is_some();
            let resp = self
                .http
                .post(self.url.clone())
                .headers(headers)
                .body(text.clone())
                .send()
                .await
                .map_err(|e| {
                    if e.is_connect() {
                        net_error(e)
                    } else if e.is_timeout() {
                        McpError::Timeout
                    } else {
                        McpError::Ambiguous
                    }
                })?;
            let status = resp.status().as_u16();
            if status == 401 || status == 403 {
                // A 401 means the request was not processed: safe to retry
                // once after a refresh.
                if status == 401 && !refreshed && self.creds.refresh_after_401().await {
                    refreshed = true;
                    continue;
                }
                tracing::info!(status, "MCP server refused our credentials");
                return Err(McpError::NeedsSignIn);
            }
            if status == 404 && had_session {
                *self.session.lock().unwrap() = None;
                return Err(McpError::SessionExpired);
            }
            if let Some(sid) = resp.headers().get(SESSION_HEADER) {
                let ok = sid
                    .to_str()
                    .ok()
                    .filter(|s| {
                        !s.is_empty()
                            && s.len() <= 256
                            && s.bytes().all(|b| (0x21..=0x7e).contains(&b))
                    })
                    .map(str::to_string);
                match ok {
                    Some(s) => *self.session.lock().unwrap() = Some(s),
                    None => {
                        return Err(McpError::Protocol(
                            "the server sent an invalid session id".into(),
                        ))
                    }
                }
            }
            if !(200..300).contains(&status) {
                let detail = read_capped(resp, 4096)
                    .await
                    .map(|b| clean_server_text(&String::from_utf8_lossy(&b), 160))
                    .unwrap_or_default();
                return Err(McpError::Http { status, detail });
            }
            return Ok(resp);
        }
    }

    pub(crate) async fn notify(&self, msg: Value) -> Result<(), McpError> {
        let resp = self.post(&msg).await?;
        // 202 Accepted is the normal answer; anything else 2xx is tolerated.
        drop(resp);
        Ok(())
    }

    pub(crate) async fn request(&self, id: u64, msg: Value) -> Result<Value, McpError> {
        let resp = self.post(&msg).await?;
        if resp.status().as_u16() == 202 {
            return Err(McpError::Protocol(
                "the server accepted a request without answering it".into(),
            ));
        }
        let ctype = resp
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ctype.starts_with("text/event-stream") {
            self.read_sse(resp, id).await
        } else if ctype.starts_with("application/json") || ctype.is_empty() {
            let body = read_capped(resp, MAX_BODY_BYTES).await?;
            let text = std::str::from_utf8(&body)
                .map_err(|_| McpError::Protocol("the reply was not UTF-8".into()))?;
            let mut found = None;
            for m in protocol::parse_incoming(text)? {
                if let Some(r) = self.handle(m, id) {
                    found = Some(r);
                }
            }
            found.unwrap_or_else(|| {
                Err(McpError::Protocol(
                    "the reply did not answer our request".into(),
                ))
            })
        } else {
            Err(McpError::Protocol(format!(
                "unexpected reply type {}",
                clean_server_text(&ctype, 60)
            )))
        }
    }

    /// Read an event stream until our response arrives.
    async fn read_sse(&self, mut resp: reqwest::Response, id: u64) -> Result<Value, McpError> {
        let mut parser = SseParser::new();
        let mut total = 0usize;
        loop {
            let chunk = match resp.chunk().await {
                Ok(Some(c)) => c,
                Ok(None) => break,
                // The request was delivered; the answer was lost.
                Err(_) => return Err(McpError::Ambiguous),
            };
            total += chunk.len();
            if total > MAX_BODY_BYTES {
                return Err(McpError::Protocol("the reply stream is too large".into()));
            }
            let events = parser
                .push(&chunk)
                .map_err(|_| McpError::Protocol("the reply stream is malformed".into()))?;
            for data in events {
                if data.trim().is_empty() {
                    continue; // priming event (id only) or keep-alive
                }
                for m in protocol::parse_incoming(&data)? {
                    if let Some(r) = self.handle(m, id) {
                        return r;
                    }
                }
            }
        }
        for data in parser.finish().unwrap_or_default() {
            if data.trim().is_empty() {
                continue;
            }
            for m in protocol::parse_incoming(&data)? {
                if let Some(r) = self.handle(m, id) {
                    return r;
                }
            }
        }
        Err(McpError::Ambiguous)
    }

    /// Route one incoming message; returns the result if it answers `ours`.
    fn handle(&self, m: Incoming, ours: u64) -> Option<Result<Value, McpError>> {
        match m {
            Incoming::Response { id, result } => protocol::id_matches(&id, ours).then_some(result),
            Incoming::Notification { method } => {
                if method == "notifications/tools/list_changed" {
                    (self.events)(ServerEvent::ToolsChanged);
                }
                None
            }
            Incoming::Request { id, method } => {
                // Answer on a separate POST; never wait for it.
                let answer = protocol::answer_server_request(&id, &method);
                let http = self.http.clone();
                let url = self.url.clone();
                let headers = self.headers();
                let creds = self.creds.clone();
                self.rt.spawn(async move {
                    let mut headers = headers;
                    if let Ok(Some(t)) = creds.bearer().await {
                        if let Ok(mut v) = HeaderValue::from_str(&format!("Bearer {}", t.expose()))
                        {
                            v.set_sensitive(true);
                            headers.insert(AUTHORIZATION, v);
                        }
                    }
                    let _ = http
                        .post(url)
                        .headers(headers)
                        .body(answer.to_string())
                        .timeout(Duration::from_secs(10))
                        .send()
                        .await;
                });
                None
            }
        }
    }
}

impl Drop for HttpTransport {
    fn drop(&mut self) {
        // End the session politely (best effort, never waited for).
        let Some(sid) = self.session.lock().unwrap().take() else {
            return;
        };
        let http = self.http.clone();
        let url = self.url.clone();
        let creds = self.creds.clone();
        self.rt.spawn(async move {
            let mut req = http
                .delete(url)
                .header(SESSION_HEADER, sid)
                .timeout(Duration::from_secs(5));
            if let Ok(Some(t)) = creds.bearer_no_refresh() {
                if let Ok(mut v) = HeaderValue::from_str(&format!("Bearer {}", t.expose())) {
                    v.set_sensitive(true);
                    req = req.header(AUTHORIZATION, v);
                }
            }
            let _ = req.send().await;
        });
    }
}

/// Read a body up to `max` bytes; more is an error.
pub(crate) async fn read_capped(
    mut resp: reqwest::Response,
    max: usize,
) -> Result<Vec<u8>, McpError> {
    let mut out = Vec::new();
    loop {
        match resp.chunk().await {
            Ok(Some(c)) => {
                if out.len() + c.len() > max {
                    return Err(McpError::Protocol("the reply is too large".into()));
                }
                out.extend_from_slice(&c);
            }
            Ok(None) => return Ok(out),
            Err(_) => return Err(McpError::Ambiguous),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_https_or_loopback_http() {
        let ok = |s: &str| url_allowed(&Url::parse(s).unwrap());
        assert!(ok("https://mcp.example.invalid/mcp"));
        assert!(ok("http://127.0.0.1:9/mcp"));
        assert!(ok("http://localhost:9/mcp"));
        assert!(ok("http://[::1]:9/mcp"));
        assert!(!ok("http://mcp.example.invalid/mcp"));
        assert!(!ok("http://10.0.0.5/mcp"));
        assert!(!ok("https://user:pw@mcp.example.invalid/"));
        assert!(!ok("ftp://mcp.example.invalid/"));
    }
}
