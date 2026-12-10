//! The chat job runner: one streamed reply, or a tool loop of several (ADR 0005).
//!
//! stream -> if the model asked for tools: run them, append the results, ask
//! again -> until a plain answer, the step limit, cancellation or an error.
//! Without tools this is exactly one request, as before.

use std::collections::HashSet;
use std::sync::Arc;

use littleguy_core::config::ModelProfile;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::budget::{estimate_tokens, ChatMessage, Request, Role, ToolCallMsg};
use crate::client::Client;
use crate::error::AgentError;
use crate::handle::{AgentEvent, JobId};
use crate::sse::Delta;
use crate::tools::{cap_content, estimate_tools_tokens, ToolExecutor, ToolResult, ToolSpec};

pub(crate) struct Outcome {
    /// Messages produced after the request's own: assistant tool-call messages,
    /// tool results and the final assistant answer (without reasoning text).
    pub transcript: Vec<ChatMessage>,
    pub step_limit_reached: bool,
}

pub(crate) struct Params {
    pub profile: ModelProfile,
    pub request: Request,
    pub tools: Option<Arc<dyn ToolExecutor>>,
    pub max_tool_steps: u32,
    pub max_tool_result_bytes: usize,
}

pub(crate) type Emit<'a> = &'a (dyn Fn(AgentEvent) + Send + Sync);

struct RawCall {
    index: u32,
    id: Option<String>,
    name: String,
    arguments: String,
}

pub(crate) async fn run(
    client: &Client,
    p: Params,
    job: JobId,
    tok: &CancellationToken,
    emit: Emit<'_>,
) -> Result<Outcome, AgentError> {
    let Params {
        profile,
        mut request,
        tools,
        max_tool_steps,
        max_tool_result_bytes,
    } = p;

    // Tools are offered only when the profile says the model supports them.
    let active: Option<(Arc<dyn ToolExecutor>, Vec<ToolSpec>)> = tools
        .filter(|_| profile.supports_tools && max_tool_steps > 0)
        .and_then(|t| {
            let specs = t.specs();
            (!specs.is_empty()).then_some((t, specs))
        });
    let known: HashSet<String> = active
        .as_ref()
        .map(|(_, s)| s.iter().map(|s| s.name.clone()).collect())
        .unwrap_or_default();
    let mut used = u64::from(request.estimated_prompt_tokens);
    if let Some((_, specs)) = &active {
        request.tools = specs.clone();
        used += u64::from(estimate_tools_tokens(specs));
    }
    let available = u64::from(
        profile
            .context_tokens
            .saturating_sub(profile.max_output_tokens),
    );

    let mut transcript: Vec<ChatMessage> = Vec::new();
    let mut steps = 0u32;
    loop {
        if tok.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let mut text = String::new();
        let mut calls: Vec<RawCall> = Vec::new();
        let mut done: Option<Delta> = None;
        {
            let tools_on = active.is_some();
            let mut sink = |d: Delta| match d {
                Delta::Text(t) => {
                    text.push_str(&t);
                    emit(AgentEvent::Delta {
                        job,
                        delta: Delta::Text(t),
                    });
                }
                Delta::ToolCall {
                    index,
                    id,
                    name,
                    arguments,
                } if tools_on => calls.push(RawCall {
                    index,
                    id,
                    name,
                    arguments,
                }),
                d @ Delta::Done { .. } => done = Some(d),
                d => emit(AgentEvent::Delta { job, delta: d }),
            };
            client.chat(&request, tok, &mut sink).await?;
        }

        if calls.is_empty() {
            if let Some(d) = done {
                emit(AgentEvent::Delta { job, delta: d });
            }
            if !text.is_empty() {
                transcript.push(ChatMessage::new(Role::Assistant, text));
            }
            return Ok(Outcome {
                transcript,
                step_limit_reached: false,
            });
        }

        // The model asked for tools: record its message, run each call.
        let (exec, _) = active
            .as_ref()
            .expect("tool calls only collected when active");
        calls.sort_by_key(|c| c.index);
        let mut echoed = Vec::with_capacity(calls.len());
        for (i, c) in calls.iter().enumerate() {
            let mut id =
                c.id.clone()
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| format!("call_{steps}_{i}"));
            if echoed.iter().any(|e: &ToolCallMsg| e.id == id) {
                id = format!("{id}_{i}");
            }
            // Echo valid JSON only: servers parse this string when they apply
            // the chat template, and a bad one would fail the follow-up request.
            let arguments = match serde_json::from_str::<Value>(c.arguments.trim()) {
                Ok(_) => c.arguments.trim().to_string(),
                Err(_) => "{}".to_string(),
            };
            echoed.push(ToolCallMsg {
                id,
                name: c.name.clone(),
                arguments,
            });
        }
        used += u64::from(estimate_tokens(&text));
        for e in &echoed {
            used += u64::from(estimate_tokens(&e.name)) + u64::from(estimate_tokens(&e.arguments));
        }
        let assistant = ChatMessage::assistant_tool_calls(text, echoed.clone());
        request.messages.push(assistant.clone());
        transcript.push(assistant);

        for (c, e) in calls.iter().zip(&echoed) {
            if tok.is_cancelled() {
                return Err(AgentError::Cancelled);
            }
            emit(AgentEvent::ToolStarted {
                job,
                name: c.name.clone(),
            });
            let result = run_one(exec, &known, c, tok).await?;
            emit(AgentEvent::ToolFinished {
                job,
                name: c.name.clone(),
                user_note: result.user_note.clone(),
                is_error: result.is_error,
            });
            let remaining = available.saturating_sub(used);
            let content = fit(result.content, max_tool_result_bytes, remaining);
            used += u64::from(estimate_tokens(&content));
            let msg = ChatMessage::tool_result(e.id.clone(), content);
            request.messages.push(msg.clone());
            transcript.push(msg);
        }
        request.estimated_prompt_tokens = used.min(u64::from(u32::MAX)) as u32;

        steps += 1;
        if steps >= max_tool_steps {
            if let Some(d) = done {
                emit(AgentEvent::Delta { job, delta: d });
            }
            let note = format!(
                "(I stopped after {max_tool_steps} tool steps without finishing. \
                 Ask me to continue if you want me to carry on.)"
            );
            emit(AgentEvent::Delta {
                job,
                delta: Delta::Text(format!("\n\n{note}")),
            });
            transcript.push(ChatMessage::new(Role::Assistant, note));
            return Ok(Outcome {
                transcript,
                step_limit_reached: true,
            });
        }
    }
}

/// Run one call: validate the name and arguments, then execute on a blocking
/// thread so cancellation is not held up by the tool.
async fn run_one(
    exec: &Arc<dyn ToolExecutor>,
    known: &HashSet<String>,
    call: &RawCall,
    tok: &CancellationToken,
) -> Result<ToolResult, AgentError> {
    if !known.contains(&call.name) {
        let mut names: Vec<&str> = known.iter().map(String::as_str).collect();
        names.sort_unstable();
        return Ok(ToolResult::error(format!(
            "Error: there is no tool named '{}'. Available tools: {}.",
            call.name,
            names.join(", ")
        ))
        .with_note(format!(
            "The model asked for an unknown tool ({})",
            call.name
        )));
    }
    let raw = call.arguments.trim();
    let args: Value = if raw.is_empty() {
        Value::Object(Default::default())
    } else {
        match serde_json::from_str(raw) {
            Ok(v) => v,
            Err(e) => {
                return Ok(ToolResult::error(format!(
                    "Error: the arguments were not valid JSON ({e}). Call the tool again with a valid JSON object."
                ))
                .with_note(format!("The model sent bad arguments to {}", call.name)));
            }
        }
    };
    if !args.is_object() {
        return Ok(ToolResult::error(
            "Error: the arguments must be a JSON object. Call the tool again with an object.",
        )
        .with_note(format!("The model sent bad arguments to {}", call.name)));
    }
    let (exec, name, cancel) = (exec.clone(), call.name.clone(), tok.clone());
    let handle = tokio::task::spawn_blocking(move || exec.call_cancellable(&name, &args, &cancel));
    tokio::select! {
        biased;
        _ = tok.cancelled() => Err(AgentError::Cancelled),
        r = handle => Ok(r.unwrap_or_else(|_| {
            ToolResult::error("Error: the tool crashed before it returned a result.")
                .with_note(format!("{} failed", call.name))
        })),
    }
}

/// Cap a tool result by the configured size and by what is left of the context.
fn fit(content: String, max_bytes: usize, remaining_tokens: u64) -> String {
    let content = if content.trim().is_empty() {
        "(empty result)".to_string()
    } else {
        content
    };
    // Take at most half of what is left, so a second call or another round still fits.
    let share = remaining_tokens / 2;
    if share < 32 {
        return "[tool output left out: the conversation window is full]".to_string();
    }
    let by_context = (share - 4).saturating_mul(3).min(usize::MAX as u64) as usize;
    cap_content(&content, max_bytes.min(by_context))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_caps_by_size_and_window() {
        assert_eq!(fit("abc".into(), 100, 1000), "abc");
        assert_eq!(fit("  ".into(), 100, 1000), "(empty result)");
        assert!(fit("x".repeat(500), 100, 1000).contains("truncated"));
        // 100 tokens left -> share 50 -> 46 * 3 = 138 bytes
        let c = fit("x".repeat(500), 10_000, 100);
        assert!(c.starts_with(&"x".repeat(138)) && !c.starts_with(&"x".repeat(139)));
        assert!(fit("x".into(), 100, 40).contains("window is full"));
    }
}
