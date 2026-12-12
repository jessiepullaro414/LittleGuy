//! The JSON-RPC side of a small read-only MCP server over stdio: one line
//! in, at most one line out. Shared by the mail and Teams programs.

use serde_json::{json, Value};

/// Protocol versions spoken, newest first.
const PROTOCOLS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// Who the server is, for `initialize`.
pub struct About {
    pub name: &'static str,
    pub instructions: &'static str,
}

fn reply(id: Value, result: Value) -> String {
    json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string()
}

fn error(id: Value, code: i64, message: &str) -> String {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}).to_string()
}

/// Answer one message. `tools` is the `tools/list` array; `call` runs a
/// tool by name with its arguments. Notifications get no answer.
pub fn handle(
    line: &str,
    about: &About,
    tools: impl FnOnce() -> Value,
    call: impl FnOnce(&str, &Value) -> Result<String, String>,
) -> Option<String> {
    let Ok(msg) = serde_json::from_str::<Value>(line) else {
        return Some(error(Value::Null, -32700, "That isn't JSON."));
    };
    let id = msg.get("id").cloned()?;
    let params = &msg["params"];
    Some(match msg["method"].as_str().unwrap_or("") {
        "initialize" => {
            let asked = params["protocolVersion"].as_str().unwrap_or("");
            let version = PROTOCOLS
                .iter()
                .find(|v| **v == asked)
                .unwrap_or(&PROTOCOLS[0]);
            reply(
                id,
                json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": about.name, "version": env!("CARGO_PKG_VERSION")},
                    "instructions": about.instructions,
                }),
            )
        }
        "ping" => reply(id, json!({})),
        "tools/list" => reply(id, json!({"tools": tools()})),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or("");
            let (text, failed) = match call(name, &params["arguments"]) {
                Ok(t) => (t, false),
                Err(e) => (e, true),
            };
            reply(
                id,
                json!({"content": [{"type": "text", "text": text}], "isError": failed}),
            )
        }
        _ => error(id, -32601, "No such method."),
    })
}

/// A whole number argument, kept within `low..=high`.
pub fn num(a: &Value, key: &str, default: u64, low: u64, high: u64) -> u64 {
    a[key].as_u64().unwrap_or(default).clamp(low, high)
}

/// A text argument, trimmed, at most 200 characters; `None` when empty.
pub fn word(a: &Value, key: &str) -> Option<String> {
    let s = a[key].as_str()?.trim();
    (!s.is_empty()).then(|| s.chars().take(200).collect())
}

/// `m3` -> 3, for numbers with this letter in front.
pub fn number(id: &str, letter: char) -> Option<usize> {
    id.trim()
        .strip_prefix([letter, letter.to_ascii_uppercase()])
        .and_then(|n| n.parse().ok())
        .filter(|n| *n >= 1)
}
