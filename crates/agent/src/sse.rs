//! Server-sent-events framing and OpenAI chunk decoding.
//!
//! [`SseParser`] turns raw bytes into `data` payloads; it buffers bytes and
//! decodes only complete lines, so chunk boundaries may fall mid-line or
//! mid-UTF-8-character. [`StreamDecoder`] turns payloads into [`Delta`]s.

use serde_json::Value;

use crate::error::{classify_status, truncate_chars, AgentError};

const MAX_LINE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Usage {
    pub prompt_tokens: Option<u32>,
    pub completion_tokens: Option<u32>,
    pub total_tokens: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Delta {
    Text(String),
    /// Thinking-model reasoning (`reasoning_content`); show a "thinking" state, not this text.
    Reasoning(String),
    /// A fully accumulated tool call. Emitted once, at the end of the stream,
    /// before `Done`. The job runner collects these and runs them (ADR 0005);
    /// a job without tools passes them through to the UI untouched.
    ToolCall {
        index: u32,
        id: Option<String>,
        name: String,
        arguments: String,
    },
    Done {
        finish_reason: Option<String>,
        usage: Option<Usage>,
    },
}

#[derive(Default)]
pub struct SseParser {
    buf: Vec<u8>,
    data: Option<String>,
}

impl SseParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed bytes; returns the `data` payloads of every event completed by them.
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<String>, AgentError> {
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        let mut start = 0;
        let mut i = 0;
        while i < self.buf.len() {
            let b = self.buf[i];
            let (end, next) = if b == b'\n' {
                (i, i + 1)
            } else if b == b'\r' {
                if i + 1 >= self.buf.len() {
                    break; // could be CRLF split across chunks; wait
                }
                if self.buf[i + 1] == b'\n' {
                    (i, i + 2)
                } else {
                    (i, i + 1)
                }
            } else {
                i += 1;
                continue;
            };
            let line = std::str::from_utf8(&self.buf[start..end])
                .map_err(|_| AgentError::Protocol("stream was not valid UTF-8".into()))?
                .to_string();
            Self::line(&mut self.data, &line, &mut out);
            start = next;
            i = next;
        }
        self.buf.drain(..start);
        if self.buf.len() > MAX_LINE_BYTES {
            return Err(AgentError::Protocol("stream line too long".into()));
        }
        Ok(out)
    }

    /// End of input: flush an unterminated last line and a pending event.
    pub fn finish(&mut self) -> Result<Vec<String>, AgentError> {
        let mut out = Vec::new();
        if !self.buf.is_empty() {
            let line = std::str::from_utf8(&self.buf)
                .map_err(|_| AgentError::Protocol("stream was not valid UTF-8".into()))?
                .trim_end_matches('\r')
                .to_string();
            self.buf.clear();
            Self::line(&mut self.data, &line, &mut out);
        }
        if let Some(d) = self.data.take() {
            out.push(d);
        }
        Ok(out)
    }

    fn line(data: &mut Option<String>, line: &str, out: &mut Vec<String>) {
        if line.is_empty() {
            if let Some(d) = data.take() {
                out.push(d);
            }
        } else if line.starts_with(':') {
            // comment / keep-alive
        } else {
            let (field, value) = match line.split_once(':') {
                Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
                None => (line, ""),
            };
            if field == "data" {
                match data {
                    Some(d) => {
                        d.push('\n');
                        d.push_str(value);
                    }
                    None => *data = Some(value.to_string()),
                }
            }
            // event / id / retry: not used by OpenAI-style streams
        }
    }
}

#[derive(Default)]
struct PendingTool {
    id: Option<String>,
    name: String,
    arguments: String,
}

/// Decodes OpenAI-style streamed chunks (and whole non-streaming replies).
#[derive(Default)]
pub struct StreamDecoder {
    tools: Vec<(u32, PendingTool)>,
    finish_reason: Option<String>,
    usage: Option<Usage>,
    done: bool,
    saw_finish: bool,
}

impl StreamDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_done(&self) -> bool {
        self.done
    }

    /// Handle one SSE `data` payload.
    pub fn push_data(&mut self, data: &str) -> Result<Vec<Delta>, AgentError> {
        if self.done {
            return Ok(Vec::new());
        }
        let data = data.trim();
        if data.is_empty() {
            return Ok(Vec::new());
        }
        if data == "[DONE]" {
            return Ok(self.finalize());
        }
        let v: Value = serde_json::from_str(data)
            .map_err(|e| AgentError::Protocol(format!("bad JSON in stream: {e}")))?;
        let mut out = Vec::new();
        self.absorb(&v, false, &mut out)?;
        Ok(out)
    }

    /// The byte stream ended. Fine if `[DONE]` or a finish_reason was seen.
    pub fn finish(&mut self) -> Result<Vec<Delta>, AgentError> {
        if self.done {
            return Ok(Vec::new());
        }
        if self.saw_finish {
            return Ok(self.finalize());
        }
        Err(AgentError::Protocol(
            "the stream ended before the model finished".into(),
        ))
    }

    fn finalize(&mut self) -> Vec<Delta> {
        self.done = true;
        let mut out: Vec<Delta> = std::mem::take(&mut self.tools)
            .into_iter()
            .map(|(index, t)| Delta::ToolCall {
                index,
                id: t.id,
                name: t.name,
                arguments: t.arguments,
            })
            .collect();
        out.push(Delta::Done {
            finish_reason: self.finish_reason.take(),
            usage: self.usage.take(),
        });
        out
    }

    /// Absorb one chunk (`message` false) or one complete reply (`message` true).
    fn absorb(&mut self, v: &Value, message: bool, out: &mut Vec<Delta>) -> Result<(), AgentError> {
        if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
            let text = err
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| err.to_string());
            let status = err.get("code").and_then(Value::as_u64).unwrap_or(500) as u16;
            let status = if (400..600).contains(&status) {
                status
            } else {
                500
            };
            return Err(match classify_status(status, &text, None, None) {
                AgentError::Http { excerpt, .. } => {
                    AgentError::Protocol(format!("the model reported an error: {excerpt}"))
                }
                other => other,
            });
        }
        if let Some(u) = v.get("usage").filter(|u| u.is_object()) {
            let g = |k: &str| {
                u.get(k)
                    .and_then(Value::as_u64)
                    .map(|n| n.min(u32::MAX as u64) as u32)
            };
            self.usage = Some(Usage {
                prompt_tokens: g("prompt_tokens"),
                completion_tokens: g("completion_tokens"),
                total_tokens: g("total_tokens"),
            });
        }
        let Some(choice) = v.get("choices").and_then(|c| c.get(0)) else {
            return Ok(());
        };
        let body = choice.get(if message { "message" } else { "delta" });
        if let Some(d) = body {
            if let Some(s) = d
                .get("reasoning_content")
                .or_else(|| d.get("reasoning"))
                .and_then(Value::as_str)
            {
                if !s.is_empty() {
                    out.push(Delta::Reasoning(s.to_string()));
                }
            }
            if let Some(s) = d.get("content").and_then(Value::as_str) {
                if !s.is_empty() {
                    out.push(Delta::Text(s.to_string()));
                }
            }
            if let Some(calls) = d.get("tool_calls").and_then(Value::as_array) {
                for (pos, c) in calls.iter().enumerate() {
                    self.tool_delta(c, pos as u32);
                }
            }
        }
        if let Some(fr) = choice.get("finish_reason").and_then(Value::as_str) {
            self.finish_reason = Some(fr.to_string());
            self.saw_finish = true;
        }
        Ok(())
    }

    fn tool_delta(&mut self, c: &Value, fallback_index: u32) {
        let index = c
            .get("index")
            .and_then(Value::as_u64)
            .map(|n| n as u32)
            .unwrap_or(fallback_index);
        let slot = match self.tools.iter().position(|(i, _)| *i == index) {
            Some(p) => p,
            None => {
                self.tools.push((index, PendingTool::default()));
                self.tools.len() - 1
            }
        };
        let t = &mut self.tools[slot].1;
        if let Some(id) = c.get("id").and_then(Value::as_str) {
            if !id.is_empty() {
                t.id = Some(id.to_string());
            }
        }
        if let Some(f) = c.get("function") {
            if let Some(n) = f.get("name").and_then(Value::as_str) {
                t.name.push_str(n);
            }
            if let Some(a) = f.get("arguments").and_then(Value::as_str) {
                t.arguments.push_str(a);
            }
        }
    }

    /// Decode a complete non-streaming reply into the same delta sequence.
    pub fn decode_complete(body: &str) -> Result<Vec<Delta>, AgentError> {
        let v: Value = serde_json::from_str(body).map_err(|e| {
            AgentError::Protocol(format!(
                "bad JSON reply: {e} ({})",
                truncate_chars(body, 80)
            ))
        })?;
        let mut d = StreamDecoder::new();
        let mut out = Vec::new();
        d.absorb(&v, true, &mut out)?;
        if v.get("choices").and_then(|c| c.get(0)).is_none() {
            return Err(AgentError::Protocol("reply has no choices".into()));
        }
        out.extend(d.finalize());
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events(chunks: &[&[u8]]) -> Vec<String> {
        let mut p = SseParser::new();
        let mut all = Vec::new();
        for c in chunks {
            all.extend(p.push(c).unwrap());
        }
        all.extend(p.finish().unwrap());
        all
    }

    #[test]
    fn basic_and_crlf() {
        assert_eq!(events(&[b"data: a\n\ndata: b\n\n"]), vec!["a", "b"]);
        assert_eq!(events(&[b"data: a\r\n\r\ndata: b\r\n\r\n"]), vec!["a", "b"]);
        assert_eq!(events(&[b"data: a\r\rdata: b\r\r"]), vec!["a", "b"]);
    }

    #[test]
    fn byte_at_a_time() {
        let src = b"data: one\r\n\r\n: ping\r\n\r\ndata: two\n\n";
        let chunks: Vec<&[u8]> = src.chunks(1).collect();
        assert_eq!(events(&chunks), vec!["one", "two"]);
    }

    #[test]
    fn multiline_data_comments_and_no_space() {
        assert_eq!(events(&[b": hi\ndata:x\ndata: y\n\n"]), vec!["x\ny"]);
        assert_eq!(events(&[b"event: message\nid: 4\ndata: z\n\n"]), vec!["z"]);
    }

    #[test]
    fn utf8_split_across_chunks() {
        let s = "data: h\u{e9}llo \u{1f9ad}\n\n".as_bytes();
        for cut in 1..s.len() {
            let got = events(&[&s[..cut], &s[cut..]]);
            assert_eq!(got, vec!["h\u{e9}llo \u{1f9ad}"], "cut at {cut}");
        }
    }

    #[test]
    fn invalid_utf8_is_protocol_error() {
        let mut p = SseParser::new();
        assert!(matches!(
            p.push(b"data: \xff\xfe\n\n"),
            Err(AgentError::Protocol(_))
        ));
    }

    #[test]
    fn unterminated_final_event_flushes() {
        assert_eq!(events(&[b"data: tail"]), vec!["tail"]);
    }

    fn decode(payloads: &[&str]) -> Result<Vec<Delta>, AgentError> {
        let mut d = StreamDecoder::new();
        let mut out = Vec::new();
        for p in payloads {
            out.extend(d.push_data(p)?);
        }
        out.extend(
            d.finish()
                .or_else(|e| if d.is_done() { Ok(vec![]) } else { Err(e) })?,
        );
        Ok(out)
    }

    #[test]
    fn reasoning_then_content_then_usage() {
        let out = decode(&[
            r#"{"choices":[{"delta":{"role":"assistant","content":null,"reasoning_content":"hmm "}}]}"#,
            r#"{"choices":[{"delta":{"reasoning_content":"ok"}}]}"#,
            r#"{"choices":[{"delta":{"content":"Hel"}}]}"#,
            r#"{"choices":[{"delta":{"content":"lo"},"finish_reason":null}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
            r#"{"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":5,"total_tokens":15}}"#,
            "[DONE]",
        ])
        .unwrap();
        assert_eq!(
            out,
            vec![
                Delta::Reasoning("hmm ".into()),
                Delta::Reasoning("ok".into()),
                Delta::Text("Hel".into()),
                Delta::Text("lo".into()),
                Delta::Done {
                    finish_reason: Some("stop".into()),
                    usage: Some(Usage {
                        prompt_tokens: Some(10),
                        completion_tokens: Some(5),
                        total_tokens: Some(15)
                    })
                },
            ]
        );
    }

    #[test]
    fn tool_call_accumulation() {
        let out = decode(&[
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","type":"function","function":{"name":"get_w","arguments":""}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":"eather","arguments":"{\"ci"}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":1,"id":"call_2","function":{"name":"b","arguments":"{}"}},{"index":0,"function":{"arguments":"ty\":\"X\"}"}}]}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
            "[DONE]",
        ])
        .unwrap();
        assert_eq!(out.len(), 3);
        assert_eq!(
            out[0],
            Delta::ToolCall {
                index: 0,
                id: Some("call_1".into()),
                name: "get_weather".into(),
                arguments: r#"{"city":"X"}"#.into()
            }
        );
        assert!(matches!(&out[1], Delta::ToolCall { index: 1, name, .. } if name == "b"));
        assert!(matches!(&out[2], Delta::Done { finish_reason: Some(f), .. } if f == "tool_calls"));
    }

    #[test]
    fn eof_without_done_ok_if_finished_else_error() {
        let out =
            decode(&[r#"{"choices":[{"delta":{"content":"x"},"finish_reason":"stop"}]}"#]).unwrap();
        assert!(matches!(out.last(), Some(Delta::Done { .. })));
        let e = decode(&[r#"{"choices":[{"delta":{"content":"x"}}]}"#]).unwrap_err();
        assert!(matches!(e, AgentError::Protocol(_)));
    }

    #[test]
    fn malformed_json_is_protocol_error() {
        let mut d = StreamDecoder::new();
        assert!(matches!(
            d.push_data("{not json"),
            Err(AgentError::Protocol(_))
        ));
    }

    #[test]
    fn in_stream_error_object() {
        let mut d = StreamDecoder::new();
        let e = d
            .push_data(r#"{"error":{"message":"the request exceeds the available context size","code":400}}"#)
            .unwrap_err();
        assert!(matches!(e, AgentError::ContextTooLong { .. }), "{e:?}");
        let e = d.push_data(r#"{"error":{"message":"boom"}}"#).unwrap_err();
        assert!(matches!(e, AgentError::Protocol(_)));
    }

    #[test]
    fn non_streaming_reply() {
        let out = StreamDecoder::decode_complete(
            r#"{"choices":[{"message":{"role":"assistant","content":"ok","reasoning_content":"think"},"finish_reason":"stop"}],"usage":{"prompt_tokens":3,"completion_tokens":2,"total_tokens":5}}"#,
        )
        .unwrap();
        assert_eq!(out[0], Delta::Reasoning("think".into()));
        assert_eq!(out[1], Delta::Text("ok".into()));
        assert!(matches!(&out[2], Delta::Done { usage: Some(u), .. } if u.total_tokens == Some(5)));
        assert!(StreamDecoder::decode_complete("{}").is_err());
        assert!(StreamDecoder::decode_complete("nope").is_err());
    }
}
