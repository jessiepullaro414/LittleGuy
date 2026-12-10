//! Integration tests against a local mock server (127.0.0.1 only).

mod common;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::*;
use littleguy_agent::*;
use littleguy_core::{Secret, UserText};
use tokio::io::AsyncReadExt;

fn request(p: &littleguy_core::config::ModelProfile, stream: bool) -> Request {
    let mut r = build_request(p, "You are a test.", None, &[], &UserText::new("hello")).unwrap();
    r.stream = stream;
    r
}

async fn run(client: &Client, req: &Request) -> (Vec<Delta>, Result<(), AgentError>) {
    let mut out = Vec::new();
    let mut sink = |d| out.push(d);
    let r = client.chat(req, &CancellationToken::new(), &mut sink).await;
    (out, r)
}

fn text_of(d: &[Delta]) -> String {
    d.iter()
        .filter_map(|d| {
            if let Delta::Text(t) = d {
                Some(t.as_str())
            } else {
                None
            }
        })
        .collect()
}

#[tokio::test]
async fn streams_tiny_chunks_with_auth() {
    let mock = Mock::start(|_req, mut s| async move {
        sse_headers(&mut s).await;
        let body = format!(
            ": keep-alive\r\n\r\ndata: {}\r\n\r\ndata: {}\r\n\r\n{}{}",
            r#"{"choices":[{"delta":{"reasoning_content":"think"}}]}"#,
            r#"{"choices":[{"delta":{"content":"héllo 🦭"}}]}"#,
            chunk_json(" world"),
            FINISH_AND_DONE,
        );
        dribble(&mut s, body.as_bytes(), 3, 1).await;
    })
    .await;
    let p = mock.profile();
    let c = Client::new(&p, Some(Secret::new("sk-test-key-123"))).unwrap();
    let (d, r) = run(&c, &request(&p, true)).await;
    r.unwrap();
    assert_eq!(text_of(&d), "h\u{e9}llo \u{1f9ad} world");
    assert!(d.contains(&Delta::Reasoning("think".into())));
    match d.last().unwrap() {
        Delta::Done {
            finish_reason,
            usage,
        } => {
            assert_eq!(finish_reason.as_deref(), Some("stop"));
            assert_eq!(usage.unwrap().total_tokens, Some(10));
        }
        x => panic!("{x:?}"),
    }
    let reqs = mock.requests.lock().unwrap();
    assert_eq!(reqs[0].path, "/v1/chat/completions");
    assert_eq!(
        reqs[0].header("authorization"),
        Some("Bearer sk-test-key-123")
    );
    let body: serde_json::Value = serde_json::from_str(&reqs[0].body).unwrap();
    assert_eq!(body["stream"], true);
    assert_eq!(body["messages"][0]["role"], "system");
    assert_eq!(body["messages"][1]["content"], "hello");
}

#[tokio::test]
async fn no_auth_header_without_key() {
    let mock = Mock::start(|_r, mut s| async move {
        respond(
            &mut s,
            "200 OK",
            &[("Content-Type", "application/json")],
            r#"{"choices":[{"message":{"content":"hi"},"finish_reason":"stop"}]}"#,
        )
        .await;
    })
    .await;
    let p = mock.profile();
    let c = Client::new(&p, None).unwrap();
    let (d, r) = run(&c, &request(&p, false)).await;
    r.unwrap();
    assert_eq!(text_of(&d), "hi");
    assert!(mock.requests.lock().unwrap()[0]
        .header("authorization")
        .is_none());
}

#[tokio::test]
async fn non_streaming_json() {
    let mock = Mock::start(|_r, mut s| async move {
        respond(&mut s, "200 OK", &[("Content-Type", "application/json")],
            r#"{"choices":[{"message":{"role":"assistant","content":"plain","reasoning_content":"r"},"finish_reason":"length"}],"usage":{"prompt_tokens":1,"completion_tokens":2,"total_tokens":3}}"#).await;
    })
    .await;
    let p = mock.profile();
    let c = Client::new(&p, None).unwrap();
    let (d, r) = run(&c, &request(&p, false)).await;
    r.unwrap();
    assert_eq!(d.len(), 3);
    assert_eq!(text_of(&d), "plain");
    assert!(matches!(&d[2], Delta::Done { finish_reason: Some(f), .. } if f == "length"));
    let body: serde_json::Value =
        serde_json::from_str(&mock.requests.lock().unwrap()[0].body).unwrap();
    assert_eq!(body["stream"], false);
    assert!(body.get("stream_options").is_none());
}

#[tokio::test]
async fn server_ignores_stream_flag() {
    let mock = Mock::start(|_r, mut s| async move {
        respond(
            &mut s,
            "200 OK",
            &[("Content-Type", "application/json; charset=utf-8")],
            r#"{"choices":[{"message":{"content":"whole"},"finish_reason":"stop"}]}"#,
        )
        .await;
    })
    .await;
    let p = mock.profile();
    let c = Client::new(&p, None).unwrap();
    let (d, r) = run(&c, &request(&p, true)).await;
    r.unwrap();
    assert_eq!(text_of(&d), "whole");
}

#[tokio::test]
async fn http_errors_are_classified() {
    let mock = Mock::start(|req, mut s| async move {
        let model: serde_json::Value = serde_json::from_str(&req.body).unwrap();
        match model["model"].as_str().unwrap() {
            "m401" => respond(&mut s, "401 Unauthorized", &[], r#"{"error":"bad key sk-test-key-123"}"#).await,
            "m429" => respond(&mut s, "429 Too Many Requests", &[("Retry-After", "3")], "slow").await,
            "mctx" => respond(&mut s, "400 Bad Request", &[], r#"{"error":{"code":400,"message":"request (9000 tokens) exceeds the available context size (8192 tokens), try increasing it","type":"exceed_context_size_error"}}"#).await,
            _ => respond(&mut s, "500 Internal Server Error", &[], &"z".repeat(5000)).await,
        }
    })
    .await;
    let p = mock.profile();
    let c = Client::new(&p, Some(Secret::new("sk-test-key-123"))).unwrap();
    let go = |m: &'static str| {
        let c = &c;
        let mut r = request(&p, true);
        r.model = m.into();
        async move { run(c, &r).await.1.unwrap_err() }
    };
    let e = go("m401").await;
    assert!(matches!(e, AgentError::Unauthorized { status: 401 }));
    assert!(!format!("{e} {e:?}").contains("sk-test-key"));
    match go("m429").await {
        AgentError::RateLimited { retry_after } => {
            assert_eq!(retry_after, Some(Duration::from_secs(3)))
        }
        e => panic!("{e:?}"),
    }
    assert!(matches!(
        go("mctx").await,
        AgentError::ContextTooLong { .. }
    ));
    match go("m500").await {
        AgentError::Http {
            status: 500,
            excerpt,
        } => assert!(excerpt.len() < 320),
        e => panic!("{e:?}"),
    }
    // exactly one request each: no automatic retry
    assert_eq!(mock.requests.lock().unwrap().len(), 4);
}

#[tokio::test]
async fn connection_refused_is_connect_error() {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    drop(l);
    let p = profile(&format!("http://127.0.0.1:{port}/v1"));
    let c = Client::new(&p, None).unwrap();
    let e = run(&c, &request(&p, true)).await.1.unwrap_err();
    assert!(matches!(e, AgentError::Connect(_)), "{e:?}");
}

#[tokio::test]
async fn plain_http_to_non_local_host_needs_allow_http() {
    let p = profile("http://192.168.0.50:8080/v1");
    assert!(matches!(Client::new(&p, None), Err(AgentError::Config(_))));
    let mut p2 = p.clone();
    p2.allow_http = true;
    assert!(Client::new(&p2, None).is_ok());
}

#[tokio::test]
async fn stalled_stream_hits_idle_timeout() {
    let mock = Mock::start(|_r, mut s| async move {
        sse_headers(&mut s).await;
        dribble(&mut s, chunk_json("first").as_bytes(), 100, 0).await;
        tokio::time::sleep(Duration::from_secs(30)).await;
    })
    .await;
    let p = mock.profile();
    let mut o = ClientOptions::from_profile(&p);
    o.idle_timeout = Duration::from_millis(400);
    let c = Client::with_options(&p, None, o).unwrap();
    let t = Instant::now();
    let (d, r) = run(&c, &request(&p, true)).await;
    assert!(
        matches!(r, Err(AgentError::Timeout(TimeoutKind::Idle))),
        "{r:?}"
    );
    assert_eq!(text_of(&d), "first");
    assert!(t.elapsed() < Duration::from_secs(3));
}

#[tokio::test]
async fn silent_server_hits_response_timeout() {
    let mock = Mock::start(|_r, s| async move {
        let _keep = s;
        tokio::time::sleep(Duration::from_secs(30)).await;
    })
    .await;
    let p = mock.profile();
    let mut o = ClientOptions::from_profile(&p);
    o.response_timeout = Duration::from_millis(300);
    let c = Client::with_options(&p, None, o).unwrap();
    let r = run(&c, &request(&p, true)).await.1;
    assert!(
        matches!(r, Err(AgentError::Timeout(TimeoutKind::Response))),
        "{r:?}"
    );
}

#[tokio::test]
async fn truncated_stream_is_protocol_error() {
    let mock = Mock::start(|_r, mut s| async move {
        sse_headers(&mut s).await;
        dribble(&mut s, chunk_json("partial").as_bytes(), 50, 0).await;
    })
    .await;
    let p = mock.profile();
    let c = Client::new(&p, None).unwrap();
    let r = run(&c, &request(&p, true)).await.1;
    assert!(matches!(r, Err(AgentError::Protocol(_))), "{r:?}");
}

/// A server that streams slowly forever and records when the client goes away.
async fn slow_forever(mut s: tokio::net::TcpStream, closed_at: Arc<AtomicU64>, epoch: Instant) {
    sse_headers(&mut s).await;
    let mut probe = [0u8; 16];
    loop {
        tokio::select! {
            n = s.read(&mut probe) => {
                if matches!(n, Ok(0) | Err(_)) {
                    closed_at.store(epoch.elapsed().as_millis() as u64 + 1, Ordering::SeqCst);
                    return;
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(50)) => {
                use tokio::io::AsyncWriteExt;
                if s.write_all(chunk_json("tick ").as_bytes()).await.is_err() {
                    closed_at.store(epoch.elapsed().as_millis() as u64 + 1, Ordering::SeqCst);
                    return;
                }
            }
        }
    }
}

#[tokio::test]
async fn cancel_closes_the_connection() {
    let closed_at = Arc::new(AtomicU64::new(0));
    let epoch = Instant::now();
    let ca = closed_at.clone();
    let mock = Mock::start(move |_r, s| slow_forever(s, ca.clone(), epoch)).await;
    let p = mock.profile();
    let c = Client::new(&p, None).unwrap();
    let cancel = CancellationToken::new();
    let cancel2 = cancel.clone();
    let cancelled_ms = Arc::new(AtomicU64::new(0));
    let cm = cancelled_ms.clone();
    let mut sink = move |d: Delta| {
        if matches!(d, Delta::Text(_)) && !cancel2.is_cancelled() {
            cm.store(epoch.elapsed().as_millis() as u64, Ordering::SeqCst);
            cancel2.cancel();
        }
    };
    let r = c.chat(&request(&p, true), &cancel, &mut sink).await;
    assert!(matches!(r, Err(AgentError::Cancelled)), "{r:?}");
    let t = Instant::now();
    while closed_at.load(Ordering::SeqCst) == 0 && t.elapsed() < Duration::from_secs(2) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let closed = closed_at.load(Ordering::SeqCst);
    assert!(closed > 0, "server never saw the socket close");
    assert!(closed - cancelled_ms.load(Ordering::SeqCst) < 1000);
}

#[tokio::test]
async fn cancel_before_any_data() {
    let mock = Mock::start(|_r, s| async move {
        let _keep = s;
        tokio::time::sleep(Duration::from_secs(30)).await
    })
    .await;
    let p = mock.profile();
    let c = Client::new(&p, None).unwrap();
    let cancel = CancellationToken::new();
    let c2 = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(150)).await;
        c2.cancel();
    });
    let mut sink = |_d: Delta| {};
    let t = Instant::now();
    let r = c.chat(&request(&p, true), &cancel, &mut sink).await;
    assert!(matches!(r, Err(AgentError::Cancelled)));
    assert!(t.elapsed() < Duration::from_secs(2));
}

fn models_mock_body() -> &'static str {
    r#"{"object":"list","data":[{"id":"mock-model","meta":{"n_ctx":2048}}]}"#
}

#[tokio::test]
async fn test_connection_reports() {
    let mock = Mock::start(|req, mut s| async move {
        match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/v1/models") => {
                respond(
                    &mut s,
                    "200 OK",
                    &[("Content-Type", "application/json")],
                    models_mock_body(),
                )
                .await
            }
            _ => {
                sse_headers(&mut s).await;
                let body = format!(
                    "data: {}\n\n{}{}",
                    r#"{"choices":[{"delta":{"reasoning_content":"hmm"}}]}"#,
                    chunk_json("ok"),
                    FINISH_AND_DONE
                );
                dribble(&mut s, body.as_bytes(), 20, 5).await;
            }
        }
    })
    .await;
    let p = mock.profile();
    let r = test_connection(&p, None).await.unwrap();
    assert!(r.model_listed);
    assert_eq!(r.server_context_tokens, Some(2048));
    assert_eq!(r.streaming_worked, Some(true));
    assert_eq!(r.reply, "ok");
    assert!(r.first_token.is_some() && r.first_token.unwrap() <= r.latency);
    assert_eq!(r.finish_reason.as_deref(), Some("stop"));
    assert!(
        r.notes.iter().any(|n| n.contains("lower context_tokens")),
        "{:?}",
        r.notes
    );
    let reqs = mock.requests.lock().unwrap();
    let probe: serde_json::Value = serde_json::from_str(&reqs.last().unwrap().body).unwrap();
    assert_eq!(probe["max_tokens"], 8);
    assert_eq!(
        probe["messages"][0]["content"],
        "Reply with the single word: ok"
    );
}

#[tokio::test]
async fn test_connection_models_404_and_reasoning_only() {
    let mock = Mock::start(|req, mut s| async move {
        match req.path.as_str() {
            "/v1/models" | "/props" => respond(&mut s, "404 Not Found", &[], "nope").await,
            _ => respond(&mut s, "200 OK", &[("Content-Type", "application/json")],
                r#"{"choices":[{"message":{"content":"","reasoning_content":"let me think"},"finish_reason":"length"}]}"#).await,
        }
    })
    .await;
    let mut p = mock.profile();
    p.supports_streaming = false;
    let r = test_connection(&p, None).await.unwrap();
    assert!(!r.model_listed && r.models.is_none());
    assert!(r.reasoning_only);
    assert_eq!(r.streaming_worked, None);
    assert_eq!(r.finish_reason.as_deref(), Some("length"));
    assert!(r.server_context_tokens.is_none());
}

#[tokio::test]
async fn test_connection_props_fallback_and_stream_fallback() {
    let mock = Mock::start(|req, mut s| async move {
        let streaming = req.body.contains("\"stream\":true");
        match req.path.as_str() {
            "/v1/models" => {
                respond(&mut s, "200 OK", &[], r#"{"data":[{"id":"mock-model"}]}"#).await
            }
            "/props" => {
                respond(
                    &mut s,
                    "200 OK",
                    &[],
                    r#"{"default_generation_settings":{"n_ctx":81920}}"#,
                )
                .await
            }
            _ if streaming => {
                sse_headers(&mut s).await;
                dribble(&mut s, b"data: {oops\n\n", 100, 0).await;
            }
            _ => {
                respond(
                    &mut s,
                    "200 OK",
                    &[("Content-Type", "application/json")],
                    r#"{"choices":[{"message":{"content":"ok"},"finish_reason":"stop"}]}"#,
                )
                .await
            }
        }
    })
    .await;
    let p = mock.profile();
    let r = test_connection(&p, None).await.unwrap();
    assert_eq!(r.server_context_tokens, Some(81920));
    assert_eq!(r.streaming_worked, Some(false));
    assert_eq!(r.reply, "ok");
}

#[tokio::test]
async fn test_connection_unauthorized() {
    let mock =
        Mock::start(
            |_r, mut s| async move { respond(&mut s, "401 Unauthorized", &[], "no").await },
        )
        .await;
    let e = test_connection(&mock.profile(), Some(Secret::new("k")))
        .await
        .unwrap_err();
    assert!(matches!(e, AgentError::Unauthorized { .. }));
}

#[tokio::test]
async fn secret_never_in_debug_or_errors() {
    let mock = Mock::start(|_r, mut s| async move {
        respond(
            &mut s,
            "500 Oops",
            &[],
            "the key was sk-very-secret-999 sorry",
        )
        .await
    })
    .await;
    let p = mock.profile();
    let c = Client::new(&p, Some(Secret::new("sk-very-secret-999"))).unwrap();
    assert!(!format!("{c:?}").contains("very-secret"));
    let req = request(&p, true);
    assert!(!format!("{req:?}").contains("hello"));
    let e = run(&c, &req).await.1.unwrap_err();
    assert!(!format!("{e} | {e:?}").contains("very-secret"));
}

// ---- facade ----

use std::sync::atomic::AtomicUsize;

fn drain_until_end(h: &AgentHandle, wakes: &AtomicUsize, job: JobId) -> Vec<AgentEvent> {
    let mut evs = Vec::new();
    let t = Instant::now();
    loop {
        while let Some(e) = h.try_recv() {
            let end = match &e {
                AgentEvent::Finished { job: j } | AgentEvent::Failed { job: j, .. } => *j == job,
                AgentEvent::ConnectionTested { job: j, .. } => *j == job,
                _ => false,
            };
            evs.push(e);
            if end {
                return evs;
            }
        }
        assert!(
            t.elapsed() < Duration::from_secs(20),
            "timed out; wakes={}",
            wakes.load(Ordering::SeqCst)
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn facade_end_to_end_and_coalescing() {
    let mock = Mock::start(|_r, mut s| async move {
        sse_headers(&mut s).await;
        let mut body = String::new();
        for i in 0..400 {
            body.push_str(&chunk_json(&format!("{i},")));
        }
        body.push_str(FINISH_AND_DONE);
        dribble(&mut s, body.as_bytes(), body.len(), 0).await;
    })
    .await;
    let p = mock.profile();
    let wakes = Arc::new(AtomicUsize::new(0));
    let w = wakes.clone();
    let h = AgentHandle::spawn(move || {
        w.fetch_add(1, Ordering::SeqCst);
    });
    let req = request(&p, true);
    let job = h.send_chat(ChatJob {
        profile: p,
        key: None,
        request: req,
    });
    // Do not drain for a moment, as a busy UI would not.
    std::thread::sleep(Duration::from_millis(600));
    let evs = drain_until_end(&h, &wakes, job);
    assert!(wakes.load(Ordering::SeqCst) > 0);
    let text: String = evs
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Delta {
                delta: Delta::Text(t),
                ..
            } => Some(t.as_str()),
            _ => None,
        })
        .collect();
    let expect: String = (0..400).map(|i| format!("{i},")).collect();
    assert_eq!(text, expect);
    assert!(
        evs.len() < 20,
        "text deltas were not merged: {} events",
        evs.len()
    );
    assert!(matches!(
        evs[evs.len() - 2],
        AgentEvent::Delta {
            delta: Delta::Done { .. },
            ..
        }
    ));
    assert!(matches!(evs.last().unwrap(), AgentEvent::Finished { .. }));
    drop(h); // clean shutdown
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn facade_cancel_and_failure_and_drop() {
    let closed_at = Arc::new(AtomicU64::new(0));
    let epoch = Instant::now();
    let ca = closed_at.clone();
    let mock = Mock::start(move |_r, s| slow_forever(s, ca.clone(), epoch)).await;
    let p = mock.profile();
    let wakes = Arc::new(AtomicUsize::new(0));
    let w = wakes.clone();
    let h = AgentHandle::spawn(move || {
        w.fetch_add(1, Ordering::SeqCst);
    });
    let req = request(&p, true);
    let job = h.send_chat(ChatJob {
        profile: p.clone(),
        key: None,
        request: req.clone(),
    });
    let t = Instant::now();
    while wakes.load(Ordering::SeqCst) == 0 && t.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(10));
    }
    h.cancel(job);
    let evs = drain_until_end(&h, &wakes, job);
    assert!(matches!(
        evs.last().unwrap(),
        AgentEvent::Failed {
            error: AgentError::Cancelled,
            ..
        }
    ));
    let t = Instant::now();
    while closed_at.load(Ordering::SeqCst) == 0 && t.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(closed_at.load(Ordering::SeqCst) > 0);

    // A second job left running when the handle is dropped must not hang the drop.
    let _job2 = h.send_chat(ChatJob {
        profile: p,
        key: None,
        request: req,
    });
    std::thread::sleep(Duration::from_millis(200));
    let t = Instant::now();
    drop(h);
    assert!(t.elapsed() < Duration::from_secs(3));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn facade_test_connection_and_bad_profile() {
    let mock = Mock::start(|req, mut s| async move {
        if req.path.ends_with("/models") {
            respond(&mut s, "200 OK", &[], models_mock_body()).await
        } else {
            respond(
                &mut s,
                "200 OK",
                &[("Content-Type", "application/json")],
                r#"{"choices":[{"message":{"content":"ok"},"finish_reason":"stop"}]}"#,
            )
            .await
        }
    })
    .await;
    let wakes = Arc::new(AtomicUsize::new(0));
    let w = wakes.clone();
    let h = AgentHandle::spawn(move || {
        w.fetch_add(1, Ordering::SeqCst);
    });
    let job = h.send_test_connection(mock.profile(), None);
    let evs = drain_until_end(&h, &wakes, job);
    assert!(
        matches!(&evs[0], AgentEvent::ConnectionTested { result: Ok(r), .. } if r.reply == "ok")
    );

    let bad = profile("ftp://nope/v1");
    let req = request(&bad, true);
    let job = h.send_chat(ChatJob {
        profile: bad,
        key: None,
        request: req,
    });
    let evs = drain_until_end(&h, &wakes, job);
    assert!(matches!(
        evs.last().unwrap(),
        AgentEvent::Failed {
            error: AgentError::Config(_),
            ..
        }
    ));
}
