//! MCP message shapes Little Guy uses, and JSON-RPC 2.0 framing.

use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::{clean_server_text, McpError};

/// The protocol version Little Guy asks for.
pub const LATEST_PROTOCOL_VERSION: &str = "2025-11-25";

/// Versions accepted when a server answers with an older one.
pub const SUPPORTED_PROTOCOL_VERSIONS: [&str; 4] =
    ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// Whether the HTTP transport sends the `MCP-Protocol-Version` header for
/// this negotiated version (introduced in 2025-06-18).
pub(crate) fn sends_version_header(v: &str) -> bool {
    v >= "2025-06-18"
}

/// Most tools one server may offer; more are ignored with a warning.
pub const MAX_TOOLS_PER_SERVER: usize = 128;
/// Most `tools/list` pages followed.
pub(crate) const MAX_LIST_PAGES: usize = 32;
/// Longest tool description passed to the model.
pub(crate) const MAX_DESCRIPTION_CHARS: usize = 1024;
/// Largest input schema accepted (serialized).
pub(crate) const MAX_SCHEMA_BYTES: usize = 32 * 1024;

/// Behaviour hints a server attaches to a tool. They are claims, not proof:
/// Little Guy only lets them make a decision stricter (see `policy`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolAnnotations {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub read_only_hint: Option<bool>,
    #[serde(default)]
    pub destructive_hint: Option<bool>,
    #[serde(default)]
    pub idempotent_hint: Option<bool>,
    #[serde(default)]
    pub open_world_hint: Option<bool>,
}

/// One tool as the server listed it.
#[derive(Debug, Clone, PartialEq)]
pub struct Tool {
    /// The server's own name for it.
    pub name: String,
    pub title: Option<String>,
    pub description: String,
    /// JSON Schema (an object schema) for the arguments.
    pub input_schema: Value,
    pub annotations: ToolAnnotations,
}

impl Tool {
    /// Parse one entry of `tools/list`. Entries without a usable name or with
    /// an oversized or non-object schema are refused (`None`).
    pub(crate) fn from_json(v: &Value) -> Option<Tool> {
        let name = v.get("name")?.as_str()?.to_string();
        if name.is_empty() || name.len() > 128 || name.chars().any(char::is_control) {
            return None;
        }
        let mut schema = v
            .get("inputSchema")
            .cloned()
            .unwrap_or_else(|| json!({"type": "object"}));
        if !schema.is_object() || schema.to_string().len() > MAX_SCHEMA_BYTES {
            return None;
        }
        match schema.get("type") {
            None => {
                schema["type"] = json!("object");
            }
            Some(t) if t == "object" => {}
            Some(_) => return None,
        }
        let annotations = v
            .get("annotations")
            .and_then(|a| serde_json::from_value(a.clone()).ok())
            .unwrap_or_default();
        let description = v
            .get("description")
            .and_then(Value::as_str)
            .map(|d| {
                let d: String = d
                    .chars()
                    .map(|c| if c.is_control() && c != '\n' { ' ' } else { c })
                    .collect();
                let mut it = d.chars();
                let cut: String = it.by_ref().take(MAX_DESCRIPTION_CHARS).collect();
                if it.next().is_some() {
                    format!("{cut}...")
                } else {
                    cut
                }
            })
            .unwrap_or_default();
        let title = v
            .get("title")
            .and_then(Value::as_str)
            .map(|t| clean_server_text(t, 100));
        Some(Tool {
            name,
            title,
            description,
            input_schema: schema,
            annotations,
        })
    }
}

/// What `initialize` told us about the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerInfo {
    pub protocol_version: String,
    pub name: String,
    pub version: String,
}

/// `initialize` request parameters.
pub(crate) fn initialize_params(client_version: &str) -> Value {
    json!({
        "protocolVersion": LATEST_PROTOCOL_VERSION,
        "capabilities": {},
        "clientInfo": { "name": "little-guy", "title": "Little Guy", "version": client_version },
    })
}

/// Check an `initialize` result and pick out what we keep.
pub(crate) fn parse_initialize(result: &Value) -> Result<ServerInfo, McpError> {
    let v = result
        .get("protocolVersion")
        .and_then(Value::as_str)
        .ok_or_else(|| McpError::Protocol("initialize result has no protocolVersion".into()))?;
    if !SUPPORTED_PROTOCOL_VERSIONS.contains(&v) {
        return Err(McpError::Version(clean_server_text(v, 40)));
    }
    let info = result.get("serverInfo");
    let s = |k: &str| {
        info.and_then(|i| i.get(k))
            .and_then(Value::as_str)
            .map(|x| clean_server_text(x, 80))
            .unwrap_or_default()
    };
    Ok(ServerInfo {
        protocol_version: v.to_string(),
        name: s("name"),
        version: s("version"),
    })
}

// ---- JSON-RPC ----

/// A message from the server.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Incoming {
    Response {
        id: Value,
        result: Result<Value, McpError>,
    },
    Notification {
        method: String,
    },
    Request {
        id: Value,
        method: String,
    },
}

pub(crate) fn request(id: u64, method: &str, params: Option<Value>) -> Value {
    let mut m = json!({"jsonrpc": "2.0", "id": id, "method": method});
    if let Some(p) = params {
        m["params"] = p;
    }
    m
}

pub(crate) fn notification(method: &str, params: Option<Value>) -> Value {
    let mut m = json!({"jsonrpc": "2.0", "method": method});
    if let Some(p) = params {
        m["params"] = p;
    }
    m
}

/// Our answer to a request the server sent us. We offer no client
/// capabilities, so everything except `ping` is "method not found".
pub(crate) fn answer_server_request(id: &Value, method: &str) -> Value {
    if method == "ping" {
        json!({"jsonrpc": "2.0", "id": id, "result": {}})
    } else {
        json!({"jsonrpc": "2.0", "id": id,
               "error": {"code": -32601, "message": "Method not found"}})
    }
}

/// Parse one JSON text (a message or, from older servers, a batch).
pub(crate) fn parse_incoming(text: &str) -> Result<Vec<Incoming>, McpError> {
    let v: Value = serde_json::from_str(text)
        .map_err(|_| McpError::Protocol("the server sent something that is not JSON".into()))?;
    let items = match v {
        Value::Array(a) => a,
        other => vec![other],
    };
    let mut out = Vec::with_capacity(items.len());
    for m in items {
        if let Some(x) = parse_one(m) {
            out.push(x);
        }
    }
    Ok(out)
}

fn parse_one(m: Value) -> Option<Incoming> {
    let obj = m.as_object()?;
    let method = obj.get("method").and_then(Value::as_str);
    let id = obj.get("id").filter(|i| !i.is_null()).cloned();
    match (method, id) {
        (Some(method), Some(id)) => Some(Incoming::Request {
            id,
            method: method.to_string(),
        }),
        (Some(method), None) => Some(Incoming::Notification {
            method: method.to_string(),
        }),
        (None, Some(id)) => {
            let result = if let Some(e) = obj.get("error") {
                Err(McpError::Rpc {
                    code: e.get("code").and_then(Value::as_i64).unwrap_or(0),
                    message: clean_server_text(
                        e.get("message").and_then(Value::as_str).unwrap_or(""),
                        300,
                    ),
                })
            } else {
                Ok(obj.get("result").cloned().unwrap_or(Value::Null))
            };
            Some(Incoming::Response { id, result })
        }
        (None, None) => None,
    }
}

/// Whether a response id is the one we sent (servers may echo it as a
/// number or, rarely, a string).
pub(crate) fn id_matches(id: &Value, ours: u64) -> bool {
    id.as_u64() == Some(ours) || id.as_str() == Some(ours.to_string().as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(parse_initialize(&json!({"protocolVersion": "2025-06-18"})).is_ok());
        assert!(parse_initialize(&json!({"protocolVersion": "2024-11-05"})).is_ok());
        assert!(matches!(
            parse_initialize(&json!({"protocolVersion": "1999-01-01"})),
            Err(McpError::Version(_))
        ));
        assert!(sends_version_header("2025-11-25"));
        assert!(sends_version_header("2025-06-18"));
        assert!(!sends_version_header("2025-03-26"));
    }

    #[test]
    fn parses_messages_and_batches() {
        let v = parse_incoming(
            r#"[{"jsonrpc":"2.0","id":3,"result":{"x":1}},
                {"jsonrpc":"2.0","method":"notifications/tools/list_changed"},
                {"jsonrpc":"2.0","id":"s1","method":"ping"},
                {"jsonrpc":"2.0","id":4,"error":{"code":-32602,"message":"bad\nargs"}}]"#,
        )
        .unwrap();
        assert_eq!(v.len(), 4);
        assert!(matches!(&v[0], Incoming::Response { id, result: Ok(_) } if id_matches(id, 3)));
        assert!(
            matches!(&v[1], Incoming::Notification { method } if method.ends_with("list_changed"))
        );
        assert!(matches!(&v[2], Incoming::Request { method, .. } if method == "ping"));
        assert!(
            matches!(&v[3], Incoming::Response { result: Err(McpError::Rpc { code: -32602, message }), .. } if message == "bad args")
        );
        assert!(parse_incoming("nope").is_err());
    }

    #[test]
    fn tool_parsing_is_defensive() {
        let t = Tool::from_json(&json!({
            "name": "search", "description": "Find\u{0007} things",
            "inputSchema": {"type": "object", "properties": {"q": {"type": "string"}}},
            "annotations": {"readOnlyHint": true}
        }))
        .unwrap();
        assert_eq!(t.description, "Find  things");
        assert_eq!(t.annotations.read_only_hint, Some(true));
        assert!(Tool::from_json(&json!({"name": ""})).is_none());
        assert!(Tool::from_json(&json!({"name": "x", "inputSchema": {"type": "array"}})).is_none());
        let t = Tool::from_json(&json!({"name": "x", "inputSchema": {}})).unwrap();
        assert_eq!(t.input_schema["type"], "object");
        let long = Tool::from_json(&json!({"name": "x", "description": "d".repeat(5000)})).unwrap();
        assert!(long.description.chars().count() <= MAX_DESCRIPTION_CHARS + 3);
    }

    #[test]
    fn answers_server_requests() {
        let p = answer_server_request(&json!(7), "ping");
        assert_eq!(p["result"], json!({}));
        let s = answer_server_request(&json!(8), "sampling/createMessage");
        assert_eq!(s["error"]["code"], -32601);
    }
}
