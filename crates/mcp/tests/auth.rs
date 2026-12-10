//! Browser sign-in against a mock authorization server and MCP server on
//! 127.0.0.1: discovery, registration, PKCE, state, refresh, sign-out.

mod common;

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::time::Duration;

use common::*;
use littleguy_core::Secret;
use littleguy_mcp::*;

fn params(url: &str) -> HashMap<String, String> {
    url::Url::parse(url)
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect()
}

fn replace_param(u: &str, key: &str, value: &str) -> String {
    let mut url = url::Url::parse(u).unwrap();
    let pairs: Vec<(String, String)> = url
        .query_pairs()
        .into_owned()
        .map(|(k, v)| {
            if k == key {
                (k, value.to_string())
            } else {
                (k, v)
            }
        })
        .collect();
    url.query_pairs_mut().clear().extend_pairs(pairs);
    url.to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn discovery_registration_and_sign_in() {
    let m = start_mcp(tracker_tools(), true).await;
    let (hub, vault) = new_hub(vec![http_server("tracker", &m.url())]);
    // Not signed in: the server refuses and the status says so.
    assert_eq!(
        hub.connect("tracker").await.unwrap_err(),
        McpError::NeedsSignIn
    );
    assert_eq!(hub.status("tracker"), Some(ServerStatus::NeedsSignIn));
    assert_eq!(hub.auth_status("tracker").unwrap(), AuthStatus::NotSignedIn);

    let s = hub.begin_sign_in("tracker").await.unwrap();
    let p = params(&s.authorize_url);
    assert!(s
        .authorize_url
        .starts_with(&format!("{}/authorize?", m.base())));
    assert_eq!(p["response_type"], "code");
    assert_eq!(p["code_challenge_method"], "S256");
    assert_eq!(p["code_challenge"].len(), 43);
    assert_eq!(p["resource"], m.url());
    assert_eq!(p["scope"], "issues:read", "scope from the 401 challenge");
    assert!(p["state"].len() >= 32);
    assert!(
        p["redirect_uri"].starts_with("http://127.0.0.1:")
            && p["redirect_uri"].ends_with("/callback")
    );
    assert_eq!(p["redirect_uri"], s.redirect_uri);
    // Dynamic registration used our exact redirect URI.
    let auth = m.state.auth.as_ref().unwrap();
    assert_eq!(
        auth.clients.lock().unwrap()[&p["client_id"]],
        vec![s.redirect_uri.clone()]
    );

    let status = browse(&s.authorize_url, |_, u| u.to_string()).await;
    assert_eq!(status, 200);
    s.wait().await.unwrap();

    assert!(matches!(
        hub.auth_status("tracker").unwrap(),
        AuthStatus::SignedIn {
            refreshable: true,
            ..
        }
    ));
    assert!(vault
        .names()
        .iter()
        .all(|n| n.starts_with("LittleGuy/mcp/tracker/oauth/")));
    // The hub reconnects by itself after a sign-in.
    for _ in 0..200 {
        if matches!(hub.status("tracker"), Some(ServerStatus::Ready { .. })) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        hub.status("tracker"),
        Some(ServerStatus::Ready { tools: 4 })
    );
    assert!(m
        .state
        .bearer_seen
        .lock()
        .unwrap()
        .iter()
        .any(|t| t.starts_with("at-")));
}

#[tokio::test(flavor = "multi_thread")]
async fn state_mismatch_fails_and_stores_nothing() {
    let m = start_mcp(tracker_tools(), true).await;
    let (hub, vault) = new_hub(vec![http_server("tracker", &m.url())]);
    let s = hub.begin_sign_in("tracker").await.unwrap();
    let code = browse(&s.authorize_url, |step, u| {
        if step == "callback" {
            replace_param(u, "state", "forged-state")
        } else {
            u.to_string()
        }
    })
    .await;
    assert_eq!(code, 400);
    assert_eq!(s.wait().await.unwrap_err(), McpError::StateMismatch);
    assert!(vault.names().is_empty());
    // The code was never exchanged.
    assert!(m
        .state
        .auth
        .as_ref()
        .unwrap()
        .grants
        .lock()
        .unwrap()
        .is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn pkce_mismatch_fails_the_exchange() {
    // An attacker swaps in a code issued for a different challenge: the
    // token endpoint refuses our verifier.
    let m = start_mcp(tracker_tools(), true).await;
    let (hub, vault) = new_hub(vec![http_server("tracker", &m.url())]);
    let s = hub.begin_sign_in("tracker").await.unwrap();
    browse(&s.authorize_url, |step, u| {
        if step == "authorize" {
            replace_param(
                u,
                "code_challenge",
                "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM",
            )
        } else {
            u.to_string()
        }
    })
    .await;
    let e = s.wait().await.unwrap_err();
    assert!(
        matches!(&e, McpError::Auth(m) if m.contains("invalid_grant")),
        "{e:?}"
    );
    assert!(vault.names().is_empty());
    assert_eq!(
        *m.state.auth.as_ref().unwrap().grants.lock().unwrap(),
        vec!["authorization_code"]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn sign_in_times_out_and_can_be_cancelled() {
    let m = start_mcp(tracker_tools(), true).await;
    let vault = std::sync::Arc::new(MemoryVault::new());
    let mut opts = fast_opts();
    opts.sign_in_timeout = Duration::from_millis(200);
    let hub = McpHub::with_vault(
        tokio::runtime::Handle::current(),
        vec![http_server("tracker", &m.url())],
        opts,
        vault,
    );
    let s = hub.begin_sign_in("tracker").await.unwrap();
    assert_eq!(s.wait().await.unwrap_err(), McpError::SignInTimeout);

    let s = hub.begin_sign_in("tracker").await.unwrap();
    s.cancel();
    assert_eq!(s.wait().await.unwrap_err(), McpError::Cancelled);
}

#[tokio::test(flavor = "multi_thread")]
async fn ui_thread_api_reports_open_browser_then_finished() {
    let m = start_mcp(tracker_tools(), true).await;
    let (hub, _) = new_hub(vec![http_server("tracker", &m.url())]);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let _cancel = hub.start_sign_in("tracker", move |ev| {
        let _ = tx.send(ev);
    });
    let url = match rx.recv().await.unwrap() {
        SignInEvent::OpenBrowser { url } => url,
        other => panic!("{other:?}"),
    };
    browse(&url, |_, u| u.to_string()).await;
    assert_eq!(rx.recv().await.unwrap(), SignInEvent::Finished(Ok(())));
}

async fn signed_in(
    expires_in: u64,
    access_len: usize,
) -> (McpMock, McpHub, std::sync::Arc<MemoryVault>) {
    let m = start_mcp(tracker_tools(), true).await;
    {
        let a = m.state.auth.as_ref().unwrap();
        *a.expires_in.lock().unwrap() = expires_in;
        *a.access_len.lock().unwrap() = access_len;
    }
    let (hub, vault) = new_hub(vec![http_server("tracker", &m.url())]);
    let s = hub.begin_sign_in("tracker").await.unwrap();
    browse(&s.authorize_url, |_, u| u.to_string()).await;
    s.wait().await.unwrap();
    (m, hub, vault)
}

#[tokio::test(flavor = "multi_thread")]
async fn tokens_about_to_expire_are_refreshed_first() {
    // 30 s left is inside the 60 s margin: renewed before use.
    let (m, hub, _) = signed_in(30, 24).await;
    hub.test("tracker").await.unwrap();
    let a = m.state.auth.as_ref().unwrap();
    let grants = a.grants.lock().unwrap().clone();
    assert_eq!(grants[0], "authorization_code");
    assert!(
        grants[1..].iter().all(|g| g == "refresh_token") && grants.len() >= 2,
        "{grants:?}"
    );
    // Rotated refresh tokens: the first one is no longer valid at the mock.
    assert!(!a.refresh.lock().unwrap().contains("rt-0"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_401_triggers_one_refresh_and_a_retry() {
    let (m, hub, _) = signed_in(3600, 24).await;
    hub.test("tracker").await.unwrap();
    // The server forgets every access token (as after a restart).
    let a = m.state.auth.as_ref().unwrap();
    a.access.lock().unwrap().clear();
    hub.test("tracker").await.unwrap();
    assert_eq!(a.grants.lock().unwrap().last().unwrap(), "refresh_token");

    // Now refresh is refused too: the server needs a new sign-in.
    a.access.lock().unwrap().clear();
    a.refresh.lock().unwrap().clear();
    assert_eq!(
        hub.test("tracker").await.unwrap_err(),
        McpError::NeedsSignIn
    );
    assert_eq!(hub.status("tracker"), Some(ServerStatus::NeedsSignIn));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_4kb_access_token_is_stored_split_and_sent_whole() {
    let (m, hub, vault) = signed_in(3600, 4096).await;
    let names = vault.names();
    assert!(names.len() >= 3, "{names:?}");
    for n in &names {
        assert!(vault.raw(n).unwrap().len() <= littleguy_core::credentials::MAX_SECRET_BYTES);
    }
    hub.test("tracker").await.unwrap();
    let seen = m.state.bearer_seen.lock().unwrap().clone();
    assert!(
        seen.iter().any(|t| t.len() == 4096),
        "lengths {:?}",
        seen.iter().map(String::len).collect::<Vec<_>>()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn sign_out_revokes_and_deletes() {
    let (m, hub, vault) = signed_in(3600, 24).await;
    hub.test("tracker").await.unwrap();
    assert!(hub.sign_out("tracker").await.unwrap());
    assert!(vault.names().is_empty());
    let a = m.state.auth.as_ref().unwrap();
    assert_eq!(a.revoked.lock().unwrap().len(), 1);
    assert!(a.revoked.lock().unwrap()[0].starts_with("rt-"));
    assert_eq!(hub.auth_status("tracker").unwrap(), AuthStatus::NotSignedIn);
    assert_eq!(hub.status("tracker"), Some(ServerStatus::Idle));
    assert!(!hub.sign_out("tracker").await.unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn configured_client_id_skips_registration() {
    let m = start_mcp(tracker_tools(), true).await;
    m.state
        .auth
        .as_ref()
        .unwrap()
        .no_registration
        .store(true, Ordering::SeqCst);
    let mut cfg = http_server("tracker", &m.url());
    let (hub, _) = new_hub(vec![cfg.clone()]);
    let e = hub.begin_sign_in("tracker").await.unwrap_err();
    assert!(
        matches!(&e, McpError::Auth(m) if m.contains("client id")),
        "{e:?}"
    );
    cfg.oauth_client_id = Some("preset-client".into());
    hub.update_servers(vec![cfg]);
    let s = hub.begin_sign_in("tracker").await.unwrap();
    assert_eq!(params(&s.authorize_url)["client_id"], "preset-client");
    assert!(m
        .state
        .auth
        .as_ref()
        .unwrap()
        .clients
        .lock()
        .unwrap()
        .is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn tokens_for_another_url_are_never_sent() {
    let (m, hub, vault) = signed_in(3600, 24).await;
    let other = start_mcp(tracker_tools(), false).await;
    hub.update_servers(vec![http_server("tracker", &other.url())]);
    hub.test("tracker").await.unwrap();
    assert!(other.state.bearer_seen.lock().unwrap().is_empty());
    assert_eq!(hub.auth_status("tracker").unwrap(), AuthStatus::NotSignedIn);
    drop(m);
    // A pasted token (credential_ref) is used when there is no sign-in.
    let mut cfg = http_server("tracker", &other.url());
    cfg.credential_ref = Some("LittleGuy/mcp/tracker".into());
    vault
        .store("LittleGuy/mcp/tracker", &Secret::new("pasted-token"))
        .unwrap();
    hub.update_servers(vec![cfg]);
    hub.test("tracker").await.unwrap();
    let seen = other.state.bearer_seen.lock().unwrap().clone();
    assert!(
        !seen.is_empty() && seen.iter().all(|t| t == "pasted-token"),
        "{seen:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn discovery_refuses_plain_http_metadata() {
    // A server whose 401 points at plain-http metadata on another host.
    let m = Mock::start(|_req, mut s| async move {
        respond(
            &mut s,
            "401 Unauthorized",
            &[(
                "WWW-Authenticate",
                "Bearer resource_metadata=\"http://meta.example.invalid/prm\"",
            )],
            "",
        )
        .await
    })
    .await;
    let (hub, _) = new_hub(vec![http_server(
        "x",
        &format!("http://127.0.0.1:{}/mcp", m.port),
    )]);
    let e = hub.begin_sign_in("x").await.unwrap_err();
    assert!(
        matches!(&e, McpError::Auth(m) if m.contains("https")),
        "{e:?}"
    );
}
