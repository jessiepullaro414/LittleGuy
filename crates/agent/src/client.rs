//! OpenAI-compatible chat client over reqwest (native TLS / SChannel on Windows).
//!
//! No automatic retries and no fallback to another provider: one call is one
//! request to the profile's base URL. Certificate verification is never relaxed.

use std::fmt;
use std::time::{Duration, Instant};

use littleguy_core::config::ModelProfile;
use littleguy_core::Secret;
use reqwest::header::{ACCEPT, CONTENT_TYPE, RETRY_AFTER};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::budget::Request;
use crate::error::{classify_status, classify_transport, truncate_chars, AgentError, TimeoutKind};
use crate::sse::{Delta, SseParser, StreamDecoder, Usage};

/// Receives each [`Delta`] as it arrives.
pub type Sink<'a> = &'a mut (dyn FnMut(Delta) + Send);

#[derive(Debug, Clone)]
pub struct ClientOptions {
    pub connect_timeout: Duration,
    /// Max silence between chunks of a started stream.
    pub idle_timeout: Duration,
    /// Time allowed for the server to start answering (headers and first
    /// chunk when streaming); the whole reply when not streaming.
    pub response_timeout: Duration,
}

impl ClientOptions {
    pub fn from_profile(p: &ModelProfile) -> Self {
        Self {
            connect_timeout: Duration::from_secs(10),
            idle_timeout: Duration::from_secs(60),
            response_timeout: Duration::from_secs(u64::from(p.timeout_secs.max(1))),
        }
    }
}

pub struct Client {
    http: reqwest::Client,
    base: String,
    origin: String,
    key: Option<Secret>,
    opts: ClientOptions,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client")
            .field("base", &self.base)
            .field("key", &self.key.as_ref().map(|_| "[redacted]"))
            .field("opts", &self.opts)
            .finish()
    }
}

impl Client {
    pub fn new(profile: &ModelProfile, key: Option<Secret>) -> Result<Client, AgentError> {
        Self::with_options(profile, key, ClientOptions::from_profile(profile))
    }

    pub fn with_options(
        profile: &ModelProfile,
        key: Option<Secret>,
        opts: ClientOptions,
    ) -> Result<Client, AgentError> {
        let url = reqwest::Url::parse(profile.base_url.trim())
            .map_err(|e| AgentError::Config(format!("base_url is not a valid URL: {e}")))?;
        let host = url.host_str().unwrap_or("");
        match url.scheme() {
            "https" => {}
            "http" => {
                let loopback = matches!(host, "localhost" | "127.0.0.1" | "[::1]");
                if !loopback && !profile.allow_http {
                    return Err(AgentError::Config(
                        "plain http needs allow_http = true (private-network servers only)".into(),
                    ));
                }
            }
            s => return Err(AgentError::Config(format!("unsupported URL scheme {s}"))),
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(AgentError::Config(
                "base_url must not contain credentials".into(),
            ));
        }
        let mut origin = url.clone();
        origin.set_path("/");
        origin.set_query(None);
        let http = reqwest::Client::builder()
            .connect_timeout(opts.connect_timeout)
            // A model API has no business redirecting; following one could
            // carry the bearer token somewhere else.
            .redirect(reqwest::redirect::Policy::none())
            .user_agent("littleguy-agent")
            .build()
            .map_err(|e| AgentError::Config(format!("could not start the HTTP client: {e}")))?;
        Ok(Client {
            http,
            base: profile.base_url.trim().trim_end_matches('/').to_string(),
            origin: origin.as_str().trim_end_matches('/').to_string(),
            key,
            opts,
        })
    }

    fn authed(&self, rb: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match &self.key {
            Some(k) => rb.bearer_auth(k.expose()),
            None => rb,
        }
    }

    fn key_str(&self) -> Option<&str> {
        self.key.as_ref().map(|k| k.expose())
    }

    /// Send one chat completion and push every [`Delta`] to `sink`. Streams when
    /// `req.stream`, otherwise waits for the whole reply and emits the same deltas.
    /// Cancelling drops the in-flight request (the connection closes).
    pub async fn chat(
        &self,
        req: &Request,
        cancel: &CancellationToken,
        sink: Sink<'_>,
    ) -> Result<(), AgentError> {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(AgentError::Cancelled),
            r = self.chat_inner(req, sink) => r,
        }
    }

    async fn chat_inner(&self, req: &Request, sink: Sink<'_>) -> Result<(), AgentError> {
        let url = format!("{}/chat/completions", self.base);
        tracing::debug!(
            stream = req.stream,
            messages = req.messages.len(),
            max_tokens = req.max_tokens,
            "chat request"
        );
        let body = req.to_json();
        let rb = self
            .authed(self.http.post(&url))
            .header(
                ACCEPT,
                if req.stream {
                    "text/event-stream"
                } else {
                    "application/json"
                },
            )
            .json(&body);

        if !req.stream {
            return tokio::time::timeout(self.opts.response_timeout, async {
                let resp = rb.send().await.map_err(map_reqwest)?;
                let resp = self.check_status(resp).await?;
                let text = resp.text().await.map_err(map_body)?;
                for d in StreamDecoder::decode_complete(&text)? {
                    sink(d);
                }
                Ok(())
            })
            .await
            .map_err(|_| AgentError::Timeout(TimeoutKind::Response))?;
        }

        let resp = tokio::time::timeout(self.opts.response_timeout, rb.send())
            .await
            .map_err(|_| AgentError::Timeout(TimeoutKind::Response))?
            .map_err(map_reqwest)?;
        let mut resp = self.check_status(resp).await?;

        // A server that ignored `stream: true` and sent plain JSON.
        let is_json = resp
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.contains("application/json"));
        if is_json {
            let text = tokio::time::timeout(self.opts.response_timeout, resp.text())
                .await
                .map_err(|_| AgentError::Timeout(TimeoutKind::Response))?
                .map_err(map_body)?;
            for d in StreamDecoder::decode_complete(&text)? {
                sink(d);
            }
            return Ok(());
        }

        let mut parser = SseParser::new();
        let mut decoder = StreamDecoder::new();
        let mut first = true;
        loop {
            let wait = if first {
                self.opts.response_timeout
            } else {
                self.opts.idle_timeout
            };
            let chunk = tokio::time::timeout(wait, resp.chunk())
                .await
                .map_err(|_| {
                    AgentError::Timeout(if first {
                        TimeoutKind::Response
                    } else {
                        TimeoutKind::Idle
                    })
                })?;
            let Some(chunk) = chunk.map_err(map_body)? else {
                break;
            };
            first = false;
            for data in parser.push(&chunk)? {
                for d in decoder.push_data(&data)? {
                    sink(d);
                }
                if decoder.is_done() {
                    return Ok(());
                }
            }
        }
        for data in parser.finish()? {
            for d in decoder.push_data(&data)? {
                sink(d);
            }
        }
        for d in decoder.finish()? {
            sink(d);
        }
        Ok(())
    }

    async fn check_status(&self, resp: reqwest::Response) -> Result<reqwest::Response, AgentError> {
        let status = resp.status();
        if status.is_success() {
            return Ok(resp);
        }
        let retry_after = resp
            .headers()
            .get(RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let body = read_limited(resp, 16 * 1024, Duration::from_secs(10)).await;
        Err(classify_status(
            status.as_u16(),
            &body,
            retry_after.as_deref(),
            self.key_str(),
        ))
    }

    /// GET a path under the API base (`rel` like "models") or, with
    /// `from_origin`, under the server origin (like "props"). Returns status and
    /// body (capped at 1 MiB).
    async fn get_text(&self, url: String) -> Result<(u16, String), AgentError> {
        let limit = self.opts.response_timeout.min(Duration::from_secs(20));
        tokio::time::timeout(limit, async {
            let resp = self
                .authed(self.http.get(url))
                .header(ACCEPT, "application/json")
                .send()
                .await
                .map_err(map_reqwest)?;
            let status = resp.status().as_u16();
            Ok((status, read_limited(resp, 1 << 20, limit).await))
        })
        .await
        .map_err(|_| AgentError::Timeout(TimeoutKind::Response))?
    }

    /// Ids from `GET {base_url}/models`.
    pub async fn list_models(&self) -> Result<Vec<String>, AgentError> {
        let (status, text) = self.get_text(format!("{}/models", self.base)).await?;
        if !(200..=299).contains(&status) {
            return Err(classify_status(status, &text, None, self.key_str()));
        }
        parse_models(&text, "")
            .map(|m| m.ids)
            .ok_or_else(|| AgentError::Protocol("the model list was not understood".into()))
    }

    /// See [`ConnectionReport`]. Never sends anything but the fixed probe prompt.
    pub async fn test_connection(
        &self,
        profile: &ModelProfile,
        cancel: &CancellationToken,
    ) -> Result<ConnectionReport, AgentError> {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(AgentError::Cancelled),
            r = self.test_inner(profile, cancel) => r,
        }
    }

    async fn test_inner(
        &self,
        profile: &ModelProfile,
        cancel: &CancellationToken,
    ) -> Result<ConnectionReport, AgentError> {
        let mut notes = Vec::new();
        let mut report = ConnectionReport {
            profile_model: profile.model.clone(),
            ..ConnectionReport::default()
        };

        // 1. Model list. Gateways that 404 this are fine; auth and network errors are not.
        match self.get_text(format!("{}/models", self.base)).await {
            Ok((200..=299, text)) => match parse_models(&text, &profile.model) {
                Some(m) => {
                    report.model_listed = m.ids.iter().any(|i| i == &profile.model);
                    if !report.model_listed {
                        notes.push(format!(
                            "the server does not list model '{}' (it lists {} model(s))",
                            profile.model,
                            m.ids.len()
                        ));
                    }
                    report.server_context_tokens = m.n_ctx;
                    report.models = Some(m.ids);
                }
                None => notes.push("the model list reply was not understood".into()),
            },
            Ok((401 | 403, _)) => return Err(AgentError::Unauthorized { status: 401 }),
            Ok((404 | 405 | 501, _)) => {
                notes.push("the server has no model list (that is fine)".into())
            }
            Ok((s, _)) => notes.push(format!("the model list returned HTTP {s}")),
            Err(e @ (AgentError::Connect(_) | AgentError::Tls(_))) => return Err(e),
            Err(AgentError::Timeout(TimeoutKind::Connect)) => {
                return Err(AgentError::Timeout(TimeoutKind::Connect))
            }
            Err(e) => notes.push(format!("the model list failed: {e}")),
        }

        // 2. llama.cpp's /props, only if the list did not say.
        if report.server_context_tokens.is_none() {
            if let Ok((200..=299, text)) = self.get_text(format!("{}/props", self.origin)).await {
                if let Ok(v) = serde_json::from_str::<Value>(&text) {
                    report.server_context_tokens = v
                        .pointer("/default_generation_settings/n_ctx")
                        .or_else(|| v.get("n_ctx"))
                        .and_then(Value::as_u64)
                        .map(|n| n.min(u32::MAX as u64) as u32);
                }
            }
        }
        if let Some(n) = report.server_context_tokens {
            if n < profile.context_tokens {
                notes.push(format!(
                    "the server advertises a context of {n} tokens but the profile says {}; lower context_tokens",
                    profile.context_tokens
                ));
            } else if n > profile.context_tokens {
                notes.push(format!(
                    "the server advertises a context of {n} tokens; the profile uses {} (safe, but you could raise it)",
                    profile.context_tokens
                ));
            }
        }

        // 3. The probe completion.
        let started = Instant::now();
        let mut probe = Probe::default();
        let mut stream = profile.supports_streaming;
        let mut result = self
            .run_probe(profile, stream, cancel, &mut probe, started)
            .await;
        if stream && matches!(result, Err(AgentError::Protocol(_))) {
            notes.push("streaming did not work; trying without it".into());
            report.streaming_worked = Some(false);
            stream = false;
            probe = Probe::default();
            result = self
                .run_probe(profile, false, cancel, &mut probe, Instant::now())
                .await;
        }
        result?;
        if stream {
            report.streaming_worked = Some(true);
        }
        report.latency = started.elapsed();
        report.first_token = probe.first_token;
        report.finish_reason = probe.finish_reason;
        report.usage = probe.usage;
        report.reply = truncate_chars(&probe.text, 200);
        if probe.text.trim().is_empty() && !probe.reasoning.is_empty() {
            report.reasoning_only = true;
            notes.push(
                "the model spent its small test budget thinking and sent no answer text; that is normal for a thinking model"
                    .into(),
            );
        } else if probe.text.trim().is_empty() {
            notes.push("the model replied with no text".into());
        }
        report.notes = notes;
        Ok(report)
    }

    async fn run_probe(
        &self,
        profile: &ModelProfile,
        stream: bool,
        cancel: &CancellationToken,
        probe: &mut Probe,
        started: Instant,
    ) -> Result<(), AgentError> {
        let req = Request::probe(profile, stream);
        let mut sink = |d: Delta| match d {
            Delta::Text(t) => {
                probe.first_token.get_or_insert_with(|| started.elapsed());
                probe.text.push_str(&t);
            }
            Delta::Reasoning(t) => {
                probe.first_token.get_or_insert_with(|| started.elapsed());
                probe.reasoning.push_str(&t);
            }
            Delta::Done {
                finish_reason,
                usage,
            } => {
                probe.finish_reason = finish_reason;
                probe.usage = usage;
            }
            Delta::ToolCall { .. } => {}
        };
        self.chat(&req, cancel, &mut sink).await
    }
}

#[derive(Default)]
struct Probe {
    text: String,
    reasoning: String,
    first_token: Option<Duration>,
    finish_reason: Option<String>,
    usage: Option<Usage>,
}

/// What `test_connection` learned. Presentable as-is.
#[derive(Debug, Clone, Default)]
pub struct ConnectionReport {
    pub profile_model: String,
    /// Ids from `GET /models`, if the server has that endpoint.
    pub models: Option<Vec<String>>,
    pub model_listed: bool,
    /// Context size the server advertises (llama.cpp `meta.n_ctx` or `/props`).
    pub server_context_tokens: Option<u32>,
    /// `Some(false)` when streaming was configured but failed and the plain
    /// request was used; `None` when streaming is off in the profile.
    pub streaming_worked: Option<bool>,
    pub latency: Duration,
    pub first_token: Option<Duration>,
    pub finish_reason: Option<String>,
    pub usage: Option<Usage>,
    /// The (short) reply text; empty for a reasoning-only reply.
    pub reply: String,
    pub reasoning_only: bool,
    pub notes: Vec<String>,
}

struct Models {
    ids: Vec<String>,
    n_ctx: Option<u32>,
}

fn parse_models(text: &str, wanted: &str) -> Option<Models> {
    let v: Value = serde_json::from_str(text).ok()?;
    // OpenAI: data[].id. llama.cpp also has models[].model / .name.
    let items = v
        .get("data")
        .and_then(Value::as_array)
        .or_else(|| v.get("models").and_then(Value::as_array))?;
    let mut ids = Vec::new();
    let mut n_ctx = None;
    let mut first_ctx = None;
    for it in items.iter().take(500) {
        let id = it
            .get("id")
            .or_else(|| it.get("model"))
            .or_else(|| it.get("name"))
            .and_then(Value::as_str);
        let Some(id) = id else { continue };
        let ctx = it
            .pointer("/meta/n_ctx")
            .and_then(Value::as_u64)
            .map(|n| n.min(u32::MAX as u64) as u32);
        if first_ctx.is_none() {
            first_ctx = ctx;
        }
        if id == wanted {
            n_ctx = ctx;
        }
        ids.push(id.to_string());
    }
    Some(Models {
        ids,
        n_ctx: n_ctx.or(first_ctx),
    })
}

fn error_chain(e: &dyn std::error::Error) -> String {
    let mut s = e.to_string();
    let mut cur = e.source();
    while let Some(c) = cur {
        s.push_str(": ");
        s.push_str(&c.to_string());
        cur = c.source();
    }
    s
}

fn map_reqwest(e: reqwest::Error) -> AgentError {
    let e = e.without_url();
    classify_transport(&error_chain(&e), e.is_connect(), e.is_timeout())
}

fn map_body(e: reqwest::Error) -> AgentError {
    let e = e.without_url();
    if e.is_timeout() {
        AgentError::Timeout(TimeoutKind::Idle)
    } else {
        AgentError::Protocol(format!(
            "the connection dropped mid-reply ({})",
            truncate_chars(&error_chain(&e), 120)
        ))
    }
}

async fn read_limited(mut resp: reqwest::Response, max: usize, wait: Duration) -> String {
    let mut buf: Vec<u8> = Vec::new();
    let _ = tokio::time::timeout(wait, async {
        while let Ok(Some(c)) = resp.chunk().await {
            let room = max.saturating_sub(buf.len());
            buf.extend_from_slice(&c[..c.len().min(room)]);
            if buf.len() >= max {
                break;
            }
        }
    })
    .await;
    String::from_utf8_lossy(&buf).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_parsing() {
        let t = r#"{"object":"list","data":[{"id":"a","meta":{"n_ctx":4096}},{"id":"b","meta":{"n_ctx":81920}}]}"#;
        let m = parse_models(t, "b").unwrap();
        assert_eq!(m.ids, ["a", "b"]);
        assert_eq!(m.n_ctx, Some(81920));
        assert_eq!(parse_models(t, "zzz").unwrap().n_ctx, Some(4096));
        assert!(parse_models("[]", "a").is_none());
    }
}
