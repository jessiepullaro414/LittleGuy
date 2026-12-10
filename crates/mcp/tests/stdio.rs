//! stdio transport against the mock server binary (littleguy-mcp-mock-stdio).

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::*;
use littleguy_agent::ToolExecutor;
use littleguy_core::config::{McpServer, McpTransport};
use littleguy_core::Secret;
use littleguy_mcp::*;
use littleguy_store::Store;
use serde_json::{json, Value};

const MOCK: &str = env!("CARGO_BIN_EXE_littleguy-mcp-mock-stdio");

fn stdio(id: &str, args: &[&str]) -> McpServer {
    let mut command = vec![MOCK.to_string()];
    command.extend(args.iter().map(|s| s.to_string()));
    McpServer {
        id: id.into(),
        transport: McpTransport::Stdio,
        command: Some(command),
        enabled: true,
        workspaces: vec!["general".into()],
        always_allow: vec![
            "echo".into(),
            "env_probe".into(),
            "pid".into(),
            "get_status".into(),
            "slow".into(),
        ],
        allow_reads: true,
        ..Default::default()
    }
}

fn exec(hub: &McpHub) -> Arc<McpExecutor> {
    let audit = Arc::new(StoreAudit::new(Store::open_in_memory().unwrap()));
    Arc::new(McpExecutor::new(
        hub.clone(),
        None,
        Arc::new(DenyAll),
        audit,
        "general",
        None,
    ))
}

async fn call(ex: &Arc<McpExecutor>, name: &str, args: Value) -> littleguy_agent::ToolResult {
    let (ex, name) = (ex.clone(), name.to_string());
    tokio::task::spawn_blocking(move || ex.call(&name, &args))
        .await
        .unwrap()
}

/// The JSON a mock tool returned, from inside the untrusted-data wrapper.
fn payload(content: &str) -> Value {
    let start = content.find('\n').unwrap();
    let body = &content[start + 1..];
    let body = &body[body.find('\n').unwrap() + 1..];
    let end = body.rfind('\n').unwrap();
    serde_json::from_str(&body[..end]).unwrap_or(Value::String(body[..end].to_string()))
}

#[tokio::test(flavor = "multi_thread")]
async fn handshake_pages_and_calls() {
    let (hub, _) = new_hub(vec![stdio("local", &["--pages", "3"])]);
    let r = hub.test("local").await.unwrap();
    assert_eq!(r.server_name, "mock-stdio");
    assert_eq!(r.protocol_version, "2025-11-25");
    assert_eq!(r.tools.len(), 5);
    let ex = exec(&hub);
    let r = call(&ex, "local__echo", json!({"text": "hi there"})).await;
    assert!(
        !r.is_error && r.content.contains("hi there"),
        "{}",
        r.content
    );
    // Schema: `text` is required.
    let r = call(&ex, "local__echo", json!({})).await;
    assert!(r.is_error && r.content.contains("required field"));
}

#[tokio::test(flavor = "multi_thread")]
async fn older_protocol_versions_are_accepted_unknown_refused() {
    let (hub, _) = new_hub(vec![
        stdio("old", &["--version", "2025-03-26"]),
        stdio("odd", &["--version", "1999-01-01"]),
    ]);
    assert_eq!(
        hub.test("old").await.unwrap().protocol_version,
        "2025-03-26"
    );
    assert_eq!(
        hub.test("odd").await.unwrap_err(),
        McpError::Version("1999-01-01".into())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn environment_and_working_folder_are_controlled() {
    let mut cfg = stdio("local", &[]);
    cfg.credential_ref = Some("LittleGuy/mcp/local".into());
    cfg.token_env = Some("MOCK_TOKEN".into());
    cfg.env.insert("MOCK_MODE".into(), "read".into());
    let (hub, vault) = new_hub(vec![cfg]);
    vault
        .store("LittleGuy/mcp/local", &Secret::new("s3cret"))
        .unwrap();
    let ex = exec(&hub);
    // Cargo sets CARGO_MANIFEST_DIR for this test process; the child must not see it.
    assert!(std::env::var("CARGO_MANIFEST_DIR").is_ok());
    let r = call(
        &ex,
        "local__env_probe",
        json!({"names": ["CARGO_MANIFEST_DIR", "MOCK_TOKEN", "MOCK_MODE", "PATH", "RUST_LOG_STYLE_X"]}),
    )
    .await;
    assert!(!r.is_error, "{}", r.content);
    let v = payload(&r.content);
    assert_eq!(v["CARGO_MANIFEST_DIR"], Value::Null);
    assert_eq!(v["MOCK_TOKEN"], "s3cret");
    assert_eq!(v["MOCK_MODE"], "read");
    assert!(v["PATH"].is_string());
    let r = call(&ex, "local__get_status", json!({})).await;
    let dir = payload(&r.content);
    let want = std::env::temp_dir();
    assert_eq!(
        std::fs::canonicalize(dir.as_str().unwrap()).unwrap(),
        std::fs::canonicalize(want).unwrap()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crashed_server_is_restarted_on_next_use() {
    let (hub, _) = new_hub(vec![stdio("local", &["--exit-after", "1"])]);
    let ex = exec(&hub);
    let r = call(&ex, "local__pid", json!({})).await;
    let first = payload(&r.content)["pid"].as_u64().unwrap();
    // The process exits after answering; the hub notices.
    for _ in 0..200 {
        if matches!(hub.status("local"), Some(ServerStatus::Error(_))) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        matches!(hub.status("local"), Some(ServerStatus::Error(_))),
        "{:?}",
        hub.status("local")
    );
    // After the (short) cooldown the next use starts a new process.
    tokio::time::sleep(Duration::from_millis(250)).await;
    let r = call(&ex, "local__pid", json!({})).await;
    assert!(!r.is_error, "{}", r.content);
    let second = payload(&r.content)["pid"].as_u64().unwrap();
    assert_ne!(first, second);
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn a_call_in_flight_when_the_server_dies_is_ambiguous_and_not_retried() {
    let (hub, _) = new_hub(vec![stdio("local", &[])]);
    let ex = exec(&hub);
    let r = call(&ex, "local__pid", json!({})).await;
    let pid = payload(&r.content)["pid"].as_u64().unwrap();
    let ex2 = ex.clone();
    let h = tokio::task::spawn_blocking(move || ex2.call("local__slow", &json!({"ms": 5000})));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let killed = std::process::Command::new("taskkill")
        .args(["/F", "/PID", &pid.to_string()])
        .output()
        .unwrap();
    assert!(killed.status.success());
    let r = h.await.unwrap();
    assert!(r.is_error, "{}", r.content);
    assert!(
        r.content.contains("may or may not have happened"),
        "{}",
        r.content
    );
    assert!(r.content.contains("Do not repeat it"), "{}", r.content);
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_cancels_a_running_call() {
    let (hub, _) = new_hub(vec![stdio("local", &[])]);
    hub.connect("local").await.unwrap();
    let ex = exec(&hub);
    let cancel = CancellationToken::new();
    let c2 = cancel.clone();
    let ex2 = ex.clone();
    let start = std::time::Instant::now();
    let h = tokio::task::spawn_blocking(move || {
        ex2.call_cancellable("local__slow", &json!({"ms": 5000}), &c2)
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    cancel.cancel();
    let r = h.await.unwrap();
    assert!(r.is_error && r.content.contains("Stopped"), "{}", r.content);
    assert!(start.elapsed() < Duration::from_secs(3));
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn dropping_the_hub_kills_the_process_tree() {
    let (hub, _) = new_hub(vec![stdio("local", &["--child"])]);
    let ex = exec(&hub);
    let r = call(&ex, "local__pid", json!({})).await;
    let v = payload(&r.content);
    let (pid, child) = (v["pid"].as_u64().unwrap(), v["child"].as_u64().unwrap());
    assert!(alive(pid) && alive(child));
    drop(ex);
    hub.shutdown();
    drop(hub);
    for _ in 0..100 {
        if !alive(pid) && !alive(child) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!alive(pid), "server still running");
    assert!(!alive(child), "grandchild still running");
}

#[cfg(windows)]
fn alive(pid: u64) -> bool {
    let out = std::process::Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).contains(&format!("\"{pid}\""))
}
