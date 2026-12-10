//! Tiny streaming chat CLI.
//!
//!   cargo run -p littleguy-agent --example chat -- --base-url http://127.0.0.1:8080/v1 [--model ID] "prompt"
//!
//! The API key comes from LITTLEGUY_API_KEY only. Reasoning is shown dimmed on
//! stderr-style lines prefixed with "| ". Ctrl+C cancels the request cleanly.

use std::io::Write;

use littleguy_agent::*;
use littleguy_core::config::ModelProfile;
use littleguy_core::{Secret, UserText};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let mut args = std::env::args().skip(1);
    let (mut base, mut model, mut prompt) = (None, None, Vec::new());
    while let Some(a) = args.next() {
        match a.as_str() {
            "--base-url" => base = args.next(),
            "--model" => model = args.next(),
            "-h" | "--help" => return usage(),
            _ => prompt.push(a),
        }
    }
    let (Some(base), false) = (base, prompt.is_empty()) else {
        return usage();
    };
    let key = std::env::var("LITTLEGUY_API_KEY")
        .ok()
        .filter(|k| !k.is_empty())
        .map(Secret::new);
    let mut p = ModelProfile {
        id: "cli".into(),
        base_url: base,
        model: model.unwrap_or_default(),
        credential_ref: None,
        context_tokens: 8192,
        max_output_tokens: 1024,
        temperature: 0.2,
        timeout_secs: 180,
        supports_tools: false,
        supports_streaming: true,
        allow_http: true,
        supports_images: false,
    };
    let client = match Client::new(&p, key) {
        Ok(c) => c,
        Err(e) => return eprintln!("error: {e}"),
    };
    if p.model.is_empty() {
        match client.list_models().await {
            Ok(m) if !m.is_empty() => p.model = m[0].clone(),
            Ok(_) => return eprintln!("error: the server lists no models; pass --model"),
            Err(e) => return eprintln!("error: {e}"),
        }
    }
    let req = match build_request(
        &p,
        littleguy_agent::SYSTEM_POLICY,
        None,
        None,
        &[],
        &UserText::new(prompt.join(" ")),
    ) {
        Ok(r) => r,
        Err(e) => return eprintln!("error: {e}"),
    };

    let cancel = CancellationToken::new();
    let c2 = cancel.clone();
    tokio::spawn(async move {
        let _ = tokio::signal::ctrl_c().await;
        c2.cancel();
    });

    let mut in_reasoning = false;
    let mut sink = |d: Delta| {
        let mut out = std::io::stdout();
        match d {
            Delta::Reasoning(t) => {
                if !in_reasoning {
                    let _ = write!(out, "\x1b[2m| ");
                    in_reasoning = true;
                }
                let _ = write!(out, "{}", t.replace('\n', "\n| "));
            }
            Delta::Text(t) => {
                if in_reasoning {
                    let _ = write!(out, "\x1b[0m\n\n");
                    in_reasoning = false;
                }
                let _ = write!(out, "{t}");
            }
            Delta::ToolCall { name, .. } => {
                let _ = write!(out, "\n[tool call requested: {name} (not executed)]");
            }
            Delta::Done {
                finish_reason,
                usage,
            } => {
                let _ = write!(out, "\x1b[0m\n[{}", finish_reason.unwrap_or_default());
                if let Some(u) = usage {
                    let _ = write!(
                        out,
                        ", {:?} prompt + {:?} completion tokens",
                        u.prompt_tokens, u.completion_tokens
                    );
                }
                let _ = writeln!(out, "]");
            }
        }
        let _ = out.flush();
    };
    match client.chat(&req, &cancel, &mut sink).await {
        Ok(()) => {}
        Err(AgentError::Cancelled) => eprintln!("\n[cancelled]"),
        Err(e) => eprintln!("\n\x1b[0merror: {e}"),
    }
}

fn usage() {
    eprintln!("usage: chat --base-url <url ending in /v1> [--model <id>] <prompt...>\nkey: LITTLEGUY_API_KEY env var");
}
