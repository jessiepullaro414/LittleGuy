//! Typed domain events. Every event has a unique id so consumers (the event
//! log, XP awards) can deduplicate; replaying an event never double-counts.

use crate::secret::UserText;
use std::fmt;

/// 128-bit random id, shown as 32 lowercase hex digits.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EventId(pub u128);

impl EventId {
    pub fn random() -> Self {
        let mut b = [0u8; 16];
        getrandom::fill(&mut b).expect("OS random number generator unavailable");
        Self(u128::from_le_bytes(b))
    }

    pub fn parse(s: &str) -> Option<Self> {
        if s.len() != 32 {
            return None;
        }
        u128::from_str_radix(s, 16).ok().map(Self)
    }

    /// Low 64 bits, for consumers that only need a dedup key.
    pub fn short(self) -> u64 {
        self.0 as u64
    }
}

impl fmt::Display for EventId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:032x}", self.0)
    }
}

impl fmt::Debug for EventId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "EventId({self})")
    }
}

/// The built-in workspace for uncategorised work.
pub const GENERAL_WORKSPACE: &str = "general";

#[derive(Debug, Clone, PartialEq)]
pub enum DomainEvent {
    /// Raw quick-capture text was saved (durably) to the inbox.
    InboxCaptured {
        item_id: String,
        text: UserText,
    },
    /// The user sent a chat message.
    ChatSubmitted {
        text: UserText,
    },
    /// A task the user cares about was finished. Drives the celebrate animation and XP.
    TaskCompleted {
        task_id: String,
        meaningful: bool,
    },
    /// The model started or stopped working on a reply.
    AgentThinking(bool),
    /// A tool or job started or stopped running.
    WorkActive(bool),
    /// Something needs the user's attention (cleared with `false`).
    Attention(bool),
    /// Something failed; `message` is safe to show (no secrets, no raw tool output).
    Failure {
        message: String,
    },
    QuietModeChanged(bool),
    CharacterChanged {
        pack_id: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Envelope {
    pub id: EventId,
    /// Unix time in milliseconds.
    pub at_ms: u64,
    pub workspace: String,
    pub event: DomainEvent,
}

impl Envelope {
    pub fn new(workspace: impl Into<String>, event: DomainEvent) -> Self {
        Self {
            id: EventId::random(),
            at_ms: unix_ms(),
            workspace: workspace.into(),
            event,
        }
    }
}

pub fn unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_round_trip() {
        let a = EventId::random();
        let b = EventId::random();
        assert_ne!(a, b);
        assert_eq!(EventId::parse(&a.to_string()), Some(a));
        assert_eq!(a.to_string().len(), 32);
        assert_eq!(EventId::parse("xyz"), None);
    }

    #[test]
    fn event_debug_hides_user_text() {
        let e = Envelope::new(
            GENERAL_WORKSPACE,
            DomainEvent::ChatSubmitted {
                text: UserText::new("secret plans"),
            },
        );
        assert!(!format!("{e:?}").contains("secret plans"));
    }
}
