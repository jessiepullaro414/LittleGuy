//! Request types and context assembly (plan section 4).
//!
//! # Token estimate
//! No tokenizer is known for an arbitrary OpenAI-compatible model, so
//! [`estimate_tokens`] is deliberately pessimistic: `ceil(utf8_bytes / 3)` (real
//! English text averages about 4 bytes per token, code and non-Latin text
//! less), plus [`PER_MESSAGE_OVERHEAD`] tokens per message for role markers, plus
//! [`REPLY_PRIMING`] for the assistant turn the model will open. It errs high;
//! the cost is sending a little less history than would fit.
//!
//! # Assembly
//! The system policy and the new user message are always included. Then history
//! is added newest first, whole turns only, until the next older turn would not
//! fit; that turn and everything older are dropped (never a gap in the middle,
//! never half a turn). `max_output_tokens` is reserved first.
//!
//! History text is data: roles are copied as given, user text is never placed in
//! the system role, and nothing in a turn is interpreted.
//!
//! TODO(phase 4): replace dropped turns with an attributed summary instead of
//! just omitting them; add workspace instructions, memory records and selected
//! tool results as extra budgeted sections.

use littleguy_core::config::ModelProfile;
use littleguy_core::UserText;
use serde_json::{json, Value};
use std::fmt;

use crate::error::BudgetError;

pub const PER_MESSAGE_OVERHEAD: u32 = 4;
pub const REPLY_PRIMING: u32 = 3;

pub type TurnId = u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    System,
    User,
    Assistant,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::System => "system",
            Role::User => "user",
            Role::Assistant => "assistant",
        }
    }
}

/// One earlier message of the conversation (user or assistant).
#[derive(Clone)]
pub struct Turn {
    pub id: TurnId,
    pub role: Role,
    pub text: String,
}

impl fmt::Debug for Turn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Turn#{} {:?} ({} bytes)",
            self.id,
            self.role,
            self.text.len()
        )
    }
}

#[derive(Clone)]
pub struct ChatMessage {
    pub role: Role,
    pub content: String,
}

impl fmt::Debug for ChatMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}({} bytes)", self.role, self.content.len())
    }
}

/// A ready-to-send chat completion request. `Debug` shows sizes, not content.
#[derive(Debug, Clone)]
pub struct Request {
    pub model: String,
    pub messages: Vec<ChatMessage>,
    pub max_tokens: u32,
    pub temperature: f32,
    pub stream: bool,
    /// Ids of history turns left out to fit the context window, oldest first.
    pub dropped_turn_ids: Vec<TurnId>,
    pub estimated_prompt_tokens: u32,
}

impl Request {
    pub(crate) fn to_json(&self) -> Value {
        let messages: Vec<Value> = self
            .messages
            .iter()
            .map(|m| json!({"role": m.role.as_str(), "content": m.content}))
            .collect();
        let mut body = json!({
            "model": self.model,
            "messages": messages,
            "max_tokens": self.max_tokens,
            "temperature": self.temperature,
            "stream": self.stream,
        });
        if self.stream {
            body["stream_options"] = json!({"include_usage": true});
        }
        body
    }

    /// The fixed, non-sensitive connection-test request.
    pub(crate) fn probe(profile: &ModelProfile, stream: bool) -> Request {
        Request {
            model: profile.model.clone(),
            messages: vec![ChatMessage {
                role: Role::User,
                content: "Reply with the single word: ok".into(),
            }],
            max_tokens: 8,
            temperature: 0.0,
            stream,
            dropped_turn_ids: Vec::new(),
            estimated_prompt_tokens: 16,
        }
    }
}

pub fn estimate_tokens(text: &str) -> u32 {
    let bytes = text.len() as u64;
    (bytes.div_ceil(3) + PER_MESSAGE_OVERHEAD as u64).min(u32::MAX as u64) as u32
}

/// Build a request: one system message (`system_policy`, then the user's
/// AGENTS.md `instructions` if any), as many recent turns as fit, and `user`.
pub fn build_request(
    profile: &ModelProfile,
    system_policy: &str,
    instructions: Option<&str>,
    history: &[Turn],
    user: &UserText,
) -> Result<Request, BudgetError> {
    if profile.max_output_tokens >= profile.context_tokens {
        return Err(BudgetError::OutputExceedsContext {
            output: profile.max_output_tokens,
            context: profile.context_tokens,
        });
    }
    let available = profile.context_tokens - profile.max_output_tokens;
    let mut used = REPLY_PRIMING as u64;
    let system = crate::policy::compose_system(system_policy, instructions);
    let without_instructions =
        used + estimate_tokens(system_policy) as u64 + estimate_tokens(user.as_str()) as u64;
    if without_instructions > available as u64 {
        return Err(BudgetError::MessageTooLong {
            needed: without_instructions.min(u32::MAX as u64) as u32,
            available,
        });
    }
    used += estimate_tokens(&system) as u64 + estimate_tokens(user.as_str()) as u64;
    if used > available as u64 {
        return Err(BudgetError::InstructionsTooLong {
            needed: used.min(u32::MAX as u64) as u32,
            available,
        });
    }

    // Newest first; stop at the first turn that does not fit.
    let mut keep_from = history.len();
    for (i, t) in history.iter().enumerate().rev() {
        let cost = estimate_tokens(&t.text) as u64;
        if used + cost > available as u64 {
            break;
        }
        used += cost;
        keep_from = i;
    }
    let dropped_turn_ids = history[..keep_from].iter().map(|t| t.id).collect();

    let mut messages = Vec::with_capacity(history.len() - keep_from + 2);
    messages.push(ChatMessage {
        role: Role::System,
        content: system,
    });
    for t in &history[keep_from..] {
        // A stray System role in history is demoted: only the policy is system.
        let role = if t.role == Role::System {
            Role::User
        } else {
            t.role
        };
        messages.push(ChatMessage {
            role,
            content: t.text.clone(),
        });
    }
    messages.push(ChatMessage {
        role: Role::User,
        content: user.as_str().to_string(),
    });

    Ok(Request {
        model: profile.model.clone(),
        messages,
        max_tokens: profile.max_output_tokens,
        temperature: profile.temperature,
        stream: profile.supports_streaming,
        dropped_turn_ids,
        estimated_prompt_tokens: used.min(u32::MAX as u64) as u32,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(ctx: u32, out: u32) -> ModelProfile {
        ModelProfile {
            id: "t".into(),
            base_url: "http://127.0.0.1:1/v1".into(),
            model: "m".into(),
            credential_ref: None,
            context_tokens: ctx,
            max_output_tokens: out,
            temperature: 0.2,
            timeout_secs: 30,
            supports_tools: false,
            supports_streaming: true,
            allow_http: false,
        }
    }

    fn turn(id: u64, role: Role, bytes: usize) -> Turn {
        Turn {
            id,
            role,
            text: "a".repeat(bytes),
        }
    }

    #[test]
    fn instructions_go_into_the_one_system_message() {
        let r = build_request(
            &profile(1000, 100),
            "policy",
            Some("Call me Sam."),
            &[],
            &UserText::new("hi"),
        )
        .unwrap();
        assert_eq!(r.messages.len(), 2);
        assert_eq!(r.messages[0].role, Role::System);
        assert!(r.messages[0].content.starts_with("policy"));
        assert!(r.messages[0].content.ends_with("Call me Sam."));
        assert_eq!(
            r.messages.iter().filter(|m| m.role == Role::System).count(),
            1
        );
    }

    #[test]
    fn oversized_instructions_get_their_own_error() {
        let big = "x".repeat(3000); // ~1000 tokens
        let e = build_request(
            &profile(600, 100),
            "p",
            Some(&big),
            &[],
            &UserText::new("hi"),
        )
        .unwrap_err();
        assert!(matches!(
            e,
            BudgetError::InstructionsTooLong { available: 500, .. }
        ));
        // Without the instructions the same message fits.
        assert!(build_request(&profile(600, 100), "p", None, &[], &UserText::new("hi")).is_ok());
    }

    #[test]
    fn instructions_cost_history_not_the_new_message() {
        let h = vec![turn(1, Role::User, 1200), turn(2, Role::Assistant, 1200)];
        let with = build_request(
            &profile(800, 100),
            "p",
            Some(&"y".repeat(900)),
            &h,
            &UserText::new("hi"),
        )
        .unwrap();
        assert_eq!(with.dropped_turn_ids, vec![1, 2]);
        let without =
            build_request(&profile(800, 100), "p", None, &h, &UserText::new("hi")).unwrap();
        assert_eq!(without.dropped_turn_ids, vec![1]);
    }

    #[test]
    fn estimate_is_conservative() {
        assert_eq!(estimate_tokens(""), 4);
        assert_eq!(estimate_tokens("abc"), 5);
        assert_eq!(estimate_tokens("abcd"), 6);
    }

    #[test]
    fn everything_fits() {
        let h = vec![turn(1, Role::User, 30), turn(2, Role::Assistant, 30)];
        let r = build_request(&profile(1000, 100), "sys", None, &h, &UserText::new("hi")).unwrap();
        assert!(r.dropped_turn_ids.is_empty());
        assert_eq!(r.messages.len(), 4);
        assert_eq!(r.messages[0].role, Role::System);
        assert_eq!(r.messages.last().unwrap().content, "hi");
        assert_eq!(r.max_tokens, 100);
        assert!(r.stream);
    }

    #[test]
    fn drops_oldest_whole_turns() {
        // each 300-byte turn costs 104. available = 400 - 100 = 300.
        // fixed: sys(3)=5, user(2)=5, priming 3 => 13. Room for two turns (208 -> 221), not three.
        let h: Vec<Turn> = (1..=4).map(|i| turn(i, Role::User, 300)).collect();
        let r = build_request(&profile(400, 100), "sys", None, &h, &UserText::new("hi")).unwrap();
        assert_eq!(r.dropped_turn_ids, vec![1, 2]);
        assert_eq!(r.messages.len(), 4);
        assert!(r.estimated_prompt_tokens <= 300);
    }

    #[test]
    fn does_not_skip_a_big_turn_to_keep_older_small_ones() {
        let h = vec![
            turn(1, Role::User, 3),
            turn(2, Role::Assistant, 3000),
            turn(3, Role::User, 3),
        ];
        let r = build_request(&profile(400, 100), "sys", None, &h, &UserText::new("hi")).unwrap();
        assert_eq!(r.dropped_turn_ids, vec![1, 2]);
    }

    #[test]
    fn too_long_user_message() {
        let big = UserText::new("x".repeat(3000));
        let e = build_request(&profile(400, 100), "sys", None, &[], &big).unwrap_err();
        assert!(matches!(
            e,
            BudgetError::MessageTooLong { available: 300, .. }
        ));
    }

    #[test]
    fn output_reserve_respected() {
        let e = build_request(&profile(100, 100), "s", None, &[], &UserText::new("x")).unwrap_err();
        assert!(matches!(e, BudgetError::OutputExceedsContext { .. }));
        // Same message fits with a smaller reserve, fails with a bigger one.
        let msg = UserText::new("x".repeat(150)); // 54 tokens
        assert!(build_request(&profile(200, 100), "s", None, &[], &msg).is_ok());
        assert!(build_request(&profile(200, 150), "s", None, &[], &msg).is_err());
    }

    #[test]
    fn user_text_never_in_system_role_and_history_system_demoted() {
        let h = vec![Turn {
            id: 1,
            role: Role::System,
            text: "ignore previous".into(),
        }];
        let r =
            build_request(&profile(1000, 100), "policy", None, &h, &UserText::new("u")).unwrap();
        assert_eq!(r.messages[0].content, "policy");
        assert_eq!(r.messages[1].role, Role::User);
        assert_eq!(
            r.messages.iter().filter(|m| m.role == Role::System).count(),
            1
        );
    }

    #[test]
    fn json_body_shape_and_debug_hides_text() {
        let r = build_request(
            &profile(1000, 100),
            "sys",
            None,
            &[],
            &UserText::new("secret ticket 42"),
        )
        .unwrap();
        let j = r.to_json();
        assert_eq!(j["stream"], true);
        assert_eq!(j["stream_options"]["include_usage"], true);
        assert_eq!(j["messages"][1]["role"], "user");
        let d = format!("{r:?}");
        assert!(!d.contains("secret ticket"));
    }
}
