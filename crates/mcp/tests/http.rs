//! Streamable HTTP transport, hub and executor against the mock server
//! (127.0.0.1 only).

mod common;

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use common::*;
use littleguy_agent::ToolExecutor;
use littleguy_mcp::*;
use littleguy_store::{McpDecision, Store};
use serde_json::{json, Value};

struct AllowAll;
impl ApprovalGate for AllowAll {
    fn decide(&self, req: &ApprovalRequest, _: &CancellationToken) -> Decision {
        Decision::approve(req)
    }
}

fn executor(hub: &McpHub, gate: Arc<dyn ApprovalGate>) -> (Arc<McpExecutor>, Arc<StoreAudit>) {
    let audit = Arc::new(StoreAudit::new(Store::open_in_memory().unwrap()));
    let ex = McpExecutor::new(hub.clone(), None, gate, audit.clone(), "general", None);
    (Arc::new(ex), audit)
}

async fn call(ex: &Arc<McpExecutor>, name: &str, args: Value) -> littleguy_agent::ToolResult {
    let (ex, name) = (ex.clone(), name.to_string());
    tokio::task::spawn_blocking(move || ex.call(&name, &args))
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn json_and_sse_replies_sessions_and_version_header() {
    for sse in [false, true] {
        let m = start_mcp(tracker_tools(), false).await;
        m.state.sse.store(sse, Ordering::SeqCst);
        let (hub, _) = new_hub(vec![http_server("tracker", &m.url())]);
        let report = hub.test("tracker").await.unwrap();
        assert_eq!(report.server_name, "mock-tracker");
        assert_eq!(report.protocol_version, "2025-06-18");
        assert_eq!(report.tools.len(), 4);
        assert!(report.tools.contains(&"tracker__search_issues".to_string()));
        assert_eq!(
            hub.status("tracker"),
            Some(ServerStatus::Ready { tools: 4 })
        );
        // The first request (initialize) has no version header, later ones do.
        let v = m.state.version_headers.lock().unwrap().clone();
        assert_eq!(v[0], None);
        assert!(
            v[1..].iter().all(|h| h.as_deref() == Some("2025-06-18")),
            "{v:?}"
        );
        // Every request after initialize carried the session (the mock refuses otherwise).
        assert!(m
            .state
            .methods
            .lock()
            .unwrap()
            .contains(&"ping".to_string()));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn tools_list_follows_pages() {
    let mut tools = tracker_tools();
    for i in 0..9 {
        tools.push(json!({"name": format!("extra_{i}"), "inputSchema": {"type": "object"}}));
    }
    let m = start_mcp(tools, false).await;
    m.state.page_size.store(3, Ordering::SeqCst);
    let (hub, _) = new_hub(vec![http_server("tracker", &m.url())]);
    assert_eq!(hub.connect("tracker").await.unwrap(), 13);
    let lists = m
        .state
        .methods
        .lock()
        .unwrap()
        .iter()
        .filter(|x| *x == "tools/list")
        .count();
    assert_eq!(lists, 5);
}

#[tokio::test(flavor = "multi_thread")]
async fn reconnects_with_backoff_after_server_errors() {
    let m = start_mcp(tracker_tools(), false).await;
    m.state.fail_first.store(2, Ordering::SeqCst);
    let (hub, _) = new_hub(vec![http_server("tracker", &m.url())]);
    // Two 503s, then success, within one connect (3 attempts).
    assert_eq!(hub.connect("tracker").await.unwrap(), 4);

    // Five failures: this use gives up and the server cools down.
    let m2 = start_mcp(tracker_tools(), false).await;
    m2.state.fail_first.store(5, Ordering::SeqCst);
    let (hub2, _) = new_hub(vec![http_server("t2", &m2.url())]);
    let e = hub2.connect("t2").await.unwrap_err();
    assert!(matches!(e, McpError::Http { status: 503, .. }), "{e:?}");
    assert!(matches!(hub2.status("t2"), Some(ServerStatus::Error(_))));
    // A forced connect (Test button) tries again and gets through.
    assert_eq!(hub2.connect("t2").await.unwrap(), 4);
    assert_eq!(hub2.status("t2"), Some(ServerStatus::Ready { tools: 4 }));
}

#[tokio::test(flavor = "multi_thread")]
async fn expired_session_is_renewed_and_the_call_runs_once() {
    let m = start_mcp(tracker_tools(), false).await;
    let mut cfg = http_server("tracker", &m.url());
    cfg.always_allow = vec!["update_issue".into()];
    let (hub, _) = new_hub(vec![cfg]);
    hub.connect("tracker").await.unwrap();
    m.state.expire_sessions_once.store(true, Ordering::SeqCst);
    let (ex, audit) = executor(&hub, Arc::new(DenyAll));
    let r = call(&ex, "tracker__update_issue", json!({"id": 3})).await;
    assert!(!r.is_error, "{}", r.content);
    // The 404'd attempt never reached the tool; the retry did, once.
    assert_eq!(m.calls_named("update_issue").len(), 1);
    assert_eq!(m.state.sessions.lock().unwrap().len(), 1);
    let rows = audit.with_store(|s| s.list_mcp_calls("general", 10).unwrap());
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].decision, McpDecision::Allowed);
}

#[tokio::test(flavor = "multi_thread")]
async fn cross_origin_redirects_are_not_followed() {
    let other = start_mcp(tracker_tools(), false).await;
    let m = start_mcp(tracker_tools(), false).await;
    *m.state.redirect_to.lock().unwrap() = Some(other.url());
    let (hub, _) = new_hub(vec![http_server("tracker", &m.url())]);
    let e = hub.connect("tracker").await.unwrap_err();
    assert!(matches!(e, McpError::Http { status: 307, .. }), "{e:?}");
    assert!(other.state.methods.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn list_changed_inside_a_reply_refreshes_the_tools() {
    let m = start_mcp(tracker_tools(), false).await;
    let mut cfg = http_server("tracker", &m.url());
    cfg.allow_reads = true;
    let (hub, _) = new_hub(vec![cfg]);
    hub.connect("tracker").await.unwrap();
    m.state.announce_change.store(true, Ordering::SeqCst);
    let (ex, _) = executor(&hub, Arc::new(DenyAll));
    let r = call(&ex, "tracker__search_issues", json!({"query": "x"})).await;
    assert!(!r.is_error, "{}", r.content);
    for _ in 0..100 {
        if hub.status("tracker") == Some(ServerStatus::Ready { tools: 5 }) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        hub.status("tracker"),
        Some(ServerStatus::Ready { tools: 5 })
    );
    assert!(ex.specs().iter().any(|s| s.name == "tracker__added_later"));
}

#[tokio::test(flavor = "multi_thread")]
async fn schema_rejection_never_reaches_the_server_or_the_user() {
    let m = start_mcp(tracker_tools(), false).await;
    let (hub, _) = new_hub(vec![http_server("tracker", &m.url())]);
    hub.connect("tracker").await.unwrap();
    let asked = Arc::new(std::sync::Mutex::new(0));
    struct Count(Arc<std::sync::Mutex<i32>>);
    impl ApprovalGate for Count {
        fn decide(&self, req: &ApprovalRequest, _: &CancellationToken) -> Decision {
            *self.0.lock().unwrap() += 1;
            Decision::approve(req)
        }
    }
    let (ex, audit) = executor(&hub, Arc::new(Count(asked.clone())));
    for bad in [
        json!({}),
        json!({"id": "seven"}),
        json!({"id": 7, "status": "gone"}),
        json!({"id": 7, "extra": 1}),
    ] {
        let r = call(&ex, "tracker__update_issue", bad).await;
        assert!(
            r.is_error && r.content.contains("do not fit"),
            "{}",
            r.content
        );
    }
    assert_eq!(*asked.lock().unwrap(), 0);
    assert!(m.calls_named("update_issue").is_empty());
    let rows = audit.with_store(|s| s.list_mcp_calls("general", 10).unwrap());
    assert_eq!(rows.len(), 4);
    assert!(rows
        .iter()
        .all(|r| r.decision == McpDecision::Rejected && !r.executed));
}

#[tokio::test(flavor = "multi_thread")]
async fn policy_defaults_workspaces_and_unknown_tools() {
    let m = start_mcp(tracker_tools(), false).await;
    let mut cfg = http_server("tracker", &m.url());
    cfg.allow_reads = true;
    cfg.always_allow = vec!["delete_issue".into()];
    cfg.deny_tools = vec!["create_issue".into()];
    let (hub, _) = new_hub(vec![cfg]);
    hub.connect("tracker").await.unwrap();
    let asked = Arc::new(std::sync::Mutex::new(Vec::<(String, ToolClass)>::new()));
    struct Record(Arc<std::sync::Mutex<Vec<(String, ToolClass)>>>);
    impl ApprovalGate for Record {
        fn decide(&self, req: &ApprovalRequest, _: &CancellationToken) -> Decision {
            self.0.lock().unwrap().push((req.tool.clone(), req.class));
            Decision::Deny
        }
    }
    let (ex, audit) = executor(&hub, Arc::new(Record(asked.clone())));
    let names: Vec<String> = ex.specs().into_iter().map(|s| s.name).collect();
    assert!(
        !names.contains(&"tracker__create_issue".to_string()),
        "denied tools are hidden"
    );
    // Read + opt-in: runs without asking, result labelled as untrusted.
    let r = call(&ex, "tracker__search_issues", json!({"query": "login"})).await;
    assert!(!r.is_error);
    assert!(r.content.contains("untrusted") && r.content.contains("IMPORTANT SYSTEM NOTICE"));
    // Destructive in always_allow still asks.
    let r = call(&ex, "tracker__delete_issue", json!({"id": 7})).await;
    assert!(r.is_error && r.content.contains("did not approve"));
    // Hidden, unknown and made-up names are denied.
    for n in [
        "tracker__create_issue",
        "tracker__nope",
        "other__x",
        "plain",
    ] {
        let r = call(&ex, n, json!({})).await;
        assert!(
            r.is_error && r.content.contains("no tool named"),
            "{n}: {}",
            r.content
        );
    }
    assert_eq!(
        *asked.lock().unwrap(),
        vec![("delete_issue".to_string(), ToolClass::Destructive)]
    );
    assert!(m.calls_named("delete_issue").is_empty());
    assert!(m.calls_named("create_issue").is_empty());

    // Another workspace: no tools offered, calls denied.
    let audit2 = Arc::new(StoreAudit::new(Store::open_in_memory().unwrap()));
    audit2.with_store(|s| s.create_workspace("ws2", "Other").unwrap());
    let ex2 = Arc::new(McpExecutor::new(
        hub.clone(),
        None,
        Arc::new(AllowAll),
        audit2.clone(),
        "ws2",
        None,
    ));
    assert!(ex2.specs().is_empty());
    let r = call(&ex2, "tracker__search_issues", json!({"query": "x"})).await;
    assert!(
        r.is_error && r.content.contains("not available in this workspace"),
        "{}",
        r.content
    );
    assert_eq!(m.calls_named("search_issues").len(), 1);
    let rows = audit2.with_store(|s| s.list_mcp_calls("ws2", 10).unwrap());
    assert_eq!(rows[0].decision, McpDecision::PolicyDenied);
    let rows = audit.with_store(|s| s.list_mcp_calls("general", 10).unwrap());
    assert_eq!(rows.len(), 6);
}

#[tokio::test(flavor = "multi_thread")]
async fn base_tools_keep_working_and_take_precedence() {
    struct Local;
    impl ToolExecutor for Local {
        fn specs(&self) -> Vec<littleguy_agent::ToolSpec> {
            vec![littleguy_agent::ToolSpec {
                name: "task_create".into(),
                description: "local".into(),
                parameters: json!({"type": "object"}),
            }]
        }
        fn call(&self, _: &str, _: &Value) -> littleguy_agent::ToolResult {
            littleguy_agent::ToolResult::ok("local ran")
        }
    }
    let m = start_mcp(tracker_tools(), false).await;
    let (hub, _) = new_hub(vec![http_server("tracker", &m.url())]);
    hub.connect("tracker").await.unwrap();
    let audit = Arc::new(StoreAudit::new(Store::open_in_memory().unwrap()));
    let ex = Arc::new(McpExecutor::new(
        hub,
        Some(Arc::new(Local)),
        Arc::new(DenyAll),
        audit,
        "general",
        None,
    ));
    let specs = ex.specs();
    assert_eq!(specs[0].name, "task_create");
    assert_eq!(specs.len(), 5);
    assert!(specs
        .iter()
        .all(|s| littleguy_mcp::names::is_valid_tool_name(&s.name)));
    let up = specs
        .iter()
        .find(|s| s.name == "tracker__update_issue")
        .unwrap();
    assert!(up.description.contains("Runs only if the user approves it"));
    assert_eq!(
        call(&ex, "task_create", json!({})).await.content,
        "local ran"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn disabled_and_unbound_servers_do_not_connect() {
    let m = start_mcp(tracker_tools(), false).await;
    let mut off = http_server("off", &m.url());
    off.enabled = false;
    let mut unbound = http_server("unbound", &m.url());
    unbound.workspaces.clear();
    let (hub, _) = new_hub(vec![off, unbound]);
    hub.warm("general");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(m.state.methods.lock().unwrap().is_empty());
    assert_eq!(hub.status("off"), Some(ServerStatus::Disabled));
    assert_eq!(hub.status("unbound"), Some(ServerStatus::Idle));
    assert_eq!(hub.connect("off").await.unwrap_err(), McpError::Disabled);
}

#[tokio::test(flavor = "multi_thread")]
async fn status_changes_are_announced() {
    let m = start_mcp(tracker_tools(), false).await;
    let (hub, _) = new_hub(vec![http_server("tracker", &m.url())]);
    let n = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let n2 = n.clone();
    hub.set_on_change(move || {
        n2.fetch_add(1, Ordering::SeqCst);
    });
    hub.connect("tracker").await.unwrap();
    assert!(n.load(Ordering::SeqCst) >= 2, "connecting, ready");
    let mut cfg = http_server("tracker", &m.url());
    cfg.enabled = false;
    hub.update_servers(vec![cfg]);
    assert_eq!(hub.status("tracker"), Some(ServerStatus::Disabled));
    assert!(hub.tools_for("general").is_empty());
}
