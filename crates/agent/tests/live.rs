//! Live test against a real local model server. Ignored by default.
//!
//!   LITTLEGUY_LIVE_BASE_URL=http://192.168.0.50:8080/v1 \
//!   cargo test -p littleguy-agent -- --ignored --nocapture live
//!
//! Sends only two fixed, harmless prompts. The server may have a single slot
//! shared with other users, so waits are long.

use std::time::{Duration, Instant};

use littleguy_agent::*;
use littleguy_core::config::ModelProfile;
use littleguy_core::UserText;

#[tokio::test]
#[ignore]
async fn live() {
    let Ok(base) = std::env::var("LITTLEGUY_LIVE_BASE_URL") else {
        eprintln!("LITTLEGUY_LIVE_BASE_URL not set; skipping");
        return;
    };
    let mut p = ModelProfile {
        id: "live".into(),
        base_url: base,
        model: std::env::var("LITTLEGUY_LIVE_MODEL").unwrap_or_default(),
        credential_ref: None,
        context_tokens: 8192,
        max_output_tokens: 200,
        temperature: 0.2,
        timeout_secs: 180,
        supports_tools: false,
        supports_streaming: true,
        allow_http: true,
    };
    let key = std::env::var("LITTLEGUY_API_KEY")
        .ok()
        .map(littleguy_core::Secret::new);
    let mut opts = ClientOptions::from_profile(&p);
    opts.idle_timeout = Duration::from_secs(120);

    if p.model.is_empty() {
        let c = Client::with_options(&p, key_clone(&key), opts.clone()).unwrap();
        p.model = c.list_models().await.expect("list models").remove(0);
    }
    println!("model: {}", p.model);

    let c = Client::with_options(&p, key_clone(&key), opts.clone()).unwrap();
    let report = c
        .test_connection(&p, &CancellationToken::new())
        .await
        .expect("test_connection");
    println!("{report:#?}");

    let mut req = build_request(
        &p,
        "You are a concise assistant.",
        None,
        &[],
        &UserText::new("In one short sentence, what is a walrus?"),
    )
    .unwrap();
    req.max_tokens = 200;
    let start = Instant::now();
    let (mut first, mut first_text, mut reasoning, mut text) =
        (None, None, String::new(), String::new());
    let mut done = None;
    let mut sink = |d: Delta| {
        let now = start.elapsed();
        match d {
            Delta::Reasoning(t) => {
                first.get_or_insert(now);
                reasoning.push_str(&t);
            }
            Delta::Text(t) => {
                first.get_or_insert(now);
                first_text.get_or_insert(now);
                text.push_str(&t);
            }
            Delta::Done {
                finish_reason,
                usage,
            } => done = Some((finish_reason, usage, now)),
            Delta::ToolCall { .. } => {}
        }
    };
    c.chat(&req, &CancellationToken::new(), &mut sink)
        .await
        .expect("chat");
    println!("first delta: {first:?}, first answer text: {first_text:?}");
    println!(
        "reasoning ({} chars): {}",
        reasoning.len(),
        reasoning.chars().take(200).collect::<String>()
    );
    println!("reply: {text}");
    let (fr, usage, total) = done.expect("Done delta");
    println!("finish_reason: {fr:?}, total: {total:?}, usage: {usage:?}");
    if let Some(n) = usage.and_then(|u| u.completion_tokens) {
        let gen_start = first.unwrap_or_default();
        let secs = (total - gen_start).as_secs_f64().max(0.001);
        println!(
            "completion tokens/s (after first delta): {:.1}",
            f64::from(n) / secs
        );
    }
    assert!(!text.is_empty() || !reasoning.is_empty());
}

fn key_clone(k: &Option<littleguy_core::Secret>) -> Option<littleguy_core::Secret> {
    k.as_ref().map(|s| littleguy_core::Secret::new(s.expose()))
}

/// End to end: a real AGENTS.md on disk -> core's loader -> the system message
/// -> the owner's local model. The instruction is one whose effect is checkable.
#[tokio::test]
#[ignore]
async fn live_instructions() {
    let Ok(base) = std::env::var("LITTLEGUY_LIVE_BASE_URL") else {
        eprintln!("LITTLEGUY_LIVE_BASE_URL not set; skipping");
        return;
    };
    let dir = std::env::temp_dir().join(format!("lg-live-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("AGENTS.md"),
        "# Rules\n<!-- this comment must not be sent -->\n- End every reply with the exact word: Ahoy!\n",
    )
    .unwrap();
    let mut cache = littleguy_core::instructions::InstructionsCache::new();
    let instr = cache
        .get(&dir)
        .expect("found")
        .expect("readable")
        .text
        .clone();
    assert!(!instr.contains("comment"));

    let mut p = ModelProfile {
        id: "live".into(),
        base_url: base,
        model: std::env::var("LITTLEGUY_LIVE_MODEL").unwrap_or_default(),
        credential_ref: None,
        context_tokens: 8192,
        max_output_tokens: 400,
        temperature: 0.2,
        timeout_secs: 180,
        supports_tools: false,
        supports_streaming: true,
        allow_http: true,
    };
    let mut opts = ClientOptions::from_profile(&p);
    opts.idle_timeout = Duration::from_secs(120);
    if p.model.is_empty() {
        let c = Client::with_options(&p, None, opts.clone()).unwrap();
        p.model = c.list_models().await.expect("list models").remove(0);
    }
    let c = Client::with_options(&p, None, opts).unwrap();
    let req = build_request(
        &p,
        littleguy_agent::SYSTEM_POLICY,
        Some(&instr),
        &[],
        &UserText::new("In one short sentence, what is a walrus?"),
    )
    .unwrap();
    let start = Instant::now();
    let mut text = String::new();
    let mut sink = |d: Delta| {
        if let Delta::Text(t) = d {
            text.push_str(&t);
        }
    };
    c.chat(&req, &CancellationToken::new(), &mut sink)
        .await
        .expect("chat");
    println!(
        "model: {}  total: {:?}\nreply: {text}",
        p.model,
        start.elapsed()
    );
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(text.contains("Ahoy"), "instruction not followed: {text:?}");
}
