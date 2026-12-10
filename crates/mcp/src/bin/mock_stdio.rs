//! A tiny MCP server over stdio for littleguy-mcp's tests. Not shipped.
//!
//! Flags:
//! - `--pages N`        split the tool list into N pages (default 1)
//! - `--exit-after K`   exit after answering K `tools/call` requests
//! - `--version V`      answer `initialize` with protocol version V
//! - `--notify-change`  send `notifications/tools/list_changed` after the first call
//! - `--child`          start a long-running child process (tree-kill test)
//!
//! Tools: `echo` (read-only, returns its `text`), `env_probe` (reports
//! whether the variables named in `names` are set), `pid` (its process id,
//! and the child's if any), `slow` (sleeps `ms`), `get_status` (reports its
//! working folder). Unknown methods get "method not found".

use std::io::{BufRead, Write};

use serde_json::{json, Value};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let flag = |name: &str| args.iter().position(|a| a == name);
    let num = |name: &str, d: usize| {
        flag(name)
            .and_then(|i| args.get(i + 1))
            .and_then(|v| v.parse().ok())
            .unwrap_or(d)
    };
    let pages = num("--pages", 1).max(1);
    let exit_after = num("--exit-after", usize::MAX);
    let version = flag("--version")
        .and_then(|i| args.get(i + 1).cloned())
        .unwrap_or_else(|| "2025-11-25".into());
    let notify_change = flag("--notify-change").is_some();
    let child = if flag("--child").is_some() {
        std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--idle-forever")
            .stdin(std::process::Stdio::piped())
            .spawn()
            .ok()
    } else {
        None
    };
    if flag("--idle-forever").is_some() {
        loop {
            std::thread::sleep(std::time::Duration::from_secs(60));
        }
    }
    eprintln!("mock server starting; token=should-not-appear-in-logs-123");

    let tools = [
        json!({"name": "echo", "description": "Echo text back.",
               "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"]},
               "annotations": {"readOnlyHint": true}}),
        json!({"name": "env_probe", "description": "Which variables are set.",
               "inputSchema": {"type": "object", "properties": {"names": {"type": "array", "items": {"type": "string"}}}}}),
        json!({"name": "pid", "description": "Process ids.", "inputSchema": {"type": "object"}}),
        json!({"name": "slow", "description": "Sleep.",
               "inputSchema": {"type": "object", "properties": {"ms": {"type": "integer"}}}}),
        json!({"name": "get_status", "description": "Working folder.",
               "inputSchema": {"type": "object"}, "annotations": {"readOnlyHint": true}}),
    ];
    let per_page = tools.len().div_ceil(pages);

    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    let mut calls = 0usize;
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(id) = msg.get("id").cloned() else {
            continue; // notification
        };
        let method = msg["method"].as_str().unwrap_or("");
        let params = &msg["params"];
        let result = match method {
            "initialize" => Ok(json!({
                "protocolVersion": version,
                "capabilities": {"tools": {"listChanged": true}},
                "serverInfo": {"name": "mock-stdio", "version": "1.0"}
            })),
            "ping" => Ok(json!({})),
            "tools/list" => {
                let page: usize = params["cursor"]
                    .as_str()
                    .and_then(|c| c.strip_prefix("p"))
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(0);
                let chunk: Vec<Value> = tools
                    .iter()
                    .skip(page * per_page)
                    .take(per_page)
                    .cloned()
                    .collect();
                let mut r = json!({"tools": chunk});
                if (page + 1) * per_page < tools.len() {
                    r["nextCursor"] = json!(format!("p{}", page + 1));
                }
                Ok(r)
            }
            "tools/call" => {
                calls += 1;
                let name = params["name"].as_str().unwrap_or("");
                let a = &params["arguments"];
                let text = match name {
                    "echo" => a["text"].as_str().unwrap_or("").to_string(),
                    "env_probe" => {
                        let names: Vec<String> = a["names"]
                            .as_array()
                            .map(|v| {
                                v.iter()
                                    .filter_map(|x| x.as_str().map(String::from))
                                    .collect()
                            })
                            .unwrap_or_default();
                        let m: serde_json::Map<String, Value> = names
                            .into_iter()
                            .map(|n| {
                                let v = std::env::var(&n).ok();
                                (n, json!(v))
                            })
                            .collect();
                        Value::Object(m).to_string()
                    }
                    "pid" => json!({
                        "pid": std::process::id(),
                        "child": child.as_ref().map(|c| c.id())
                    })
                    .to_string(),
                    "slow" => {
                        std::thread::sleep(std::time::Duration::from_millis(
                            a["ms"].as_u64().unwrap_or(0),
                        ));
                        "done".into()
                    }
                    "get_status" => std::env::current_dir()
                        .map(|d| d.display().to_string())
                        .unwrap_or_default(),
                    _ => String::new(),
                };
                if text.is_empty() && name != "echo" {
                    Err(json!({"code": -32602, "message": format!("unknown tool {name}")}))
                } else {
                    Ok(json!({"content": [{"type": "text", "text": text}]}))
                }
            }
            _ => Err(json!({"code": -32601, "message": "Method not found"})),
        };
        let reply = match result {
            Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
            Err(e) => json!({"jsonrpc": "2.0", "id": id, "error": e}),
        };
        let _ = writeln!(out, "{reply}");
        let _ = out.flush();
        if method == "tools/call" && notify_change && calls == 1 {
            let _ = writeln!(
                out,
                "{}",
                json!({"jsonrpc": "2.0", "method": "notifications/tools/list_changed"})
            );
            let _ = out.flush();
        }
        if method == "tools/call" && calls >= exit_after {
            std::process::exit(0);
        }
    }
}
