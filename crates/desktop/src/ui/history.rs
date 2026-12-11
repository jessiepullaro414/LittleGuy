//! What was sent from the chat's input, for the Up and Down arrows: Up goes
//! back through the messages to edit and send one again, Down comes forward
//! to what was being typed. Like a shell's history, an entry edited on the
//! way keeps its edit until something is sent; the sent messages themselves
//! never change.
//!
//! In memory only. The panel fills it from the saved conversation when it
//! opens one, and empties it when the workspace changes.

/// How many messages are kept.
const MAX: usize = 50;

#[derive(Default)]
pub struct History {
    /// Oldest first.
    sent: Vec<String>,
    browse: Option<Browse>,
}

/// Going through the history: copies of what was sent, then the draft that
/// was in the input, and which of them the input shows now.
struct Browse {
    lines: Vec<String>,
    at: usize,
}

impl History {
    /// A message was sent (or is in the conversation just opened).
    pub fn push(&mut self, text: &str) {
        self.browse = None;
        // An approval answers one request; sent again it could answer another.
        if text.trim().is_empty() || crate::app::parse_approval(text).is_some() {
            return;
        }
        if self.sent.last().is_some_and(|l| l == text) {
            return;
        }
        self.sent.push(text.to_string());
        if self.sent.len() > MAX {
            self.sent.remove(0);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.sent.is_empty()
    }

    pub fn clear(&mut self) {
        *self = History::default();
    }

    /// Up: the message before the one shown. `now` is what the input says.
    /// None at the oldest.
    pub fn older(&mut self, now: &str) -> Option<String> {
        // Emptying the input starts over from the newest.
        if now.is_empty() {
            self.browse = None;
        }
        if self.sent.is_empty() {
            return None;
        }
        let b = self.browse.get_or_insert_with(|| {
            let mut lines = self.sent.clone();
            lines.push(String::new());
            Browse {
                at: lines.len() - 1,
                lines,
            }
        });
        b.step(now, -1)
    }

    /// Down: the message after the one shown, and at last the draft. None
    /// when there is nothing after it.
    pub fn newer(&mut self, now: &str) -> Option<String> {
        self.browse.as_mut()?.step(now, 1)
    }
}

impl Browse {
    fn step(&mut self, now: &str, by: isize) -> Option<String> {
        let to = self.at.checked_add_signed(by)?;
        let text = self.lines.get(to)?.clone();
        self.lines[self.at] = now.to_string();
        self.at = to;
        Some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(sent: &[&str]) -> History {
        let mut h = History::default();
        for s in sent {
            h.push(s);
        }
        h
    }

    fn some(s: &str) -> Option<String> {
        Some(s.into())
    }

    #[test]
    fn up_goes_back_and_down_returns_to_the_draft() {
        let mut h = with(&["one", "two", "three"]);
        assert_eq!(h.older("half a th"), some("three"));
        assert_eq!(h.older("three"), some("two"));
        assert_eq!(h.older("two"), some("one"));
        assert_eq!(h.older("one"), None, "the oldest stays");
        assert_eq!(h.newer("one"), some("two"));
        assert_eq!(h.newer("two"), some("three"));
        assert_eq!(h.newer("three"), some("half a th"));
        assert_eq!(h.newer("half a th"), None);
    }

    #[test]
    fn nothing_to_recall() {
        let mut h = History::default();
        assert_eq!(h.older("x"), None);
        assert_eq!(h.newer("x"), None);
        // Down without Up first does nothing.
        assert_eq!(with(&["one"]).newer("x"), None);
    }

    #[test]
    fn edits_last_until_something_is_sent() {
        let mut h = with(&["one", "two"]);
        assert_eq!(h.older(""), some("two"));
        assert_eq!(h.older("two, edited"), some("one"));
        assert_eq!(h.newer("one"), some("two, edited"));
        h.push("two, edited");
        assert_eq!(h.older(""), some("two, edited"));
        assert_eq!(h.older("two, edited"), some("two"), "what was sent stands");
    }

    #[test]
    fn emptying_the_input_starts_over() {
        let mut h = with(&["one", "two"]);
        h.older("");
        h.older("two");
        assert_eq!(h.older(""), some("two"));
    }

    #[test]
    fn repeats_and_approvals_are_not_kept() {
        let mut h = with(&["hi", "hi", "/approve", "/deny", "/approve always 0badcafe"]);
        assert_eq!(h.older(""), some("hi"));
        assert_eq!(h.older("hi"), None);
    }

    #[test]
    fn only_the_last_ones_are_kept() {
        let mut h = History::default();
        for i in 0..MAX + 5 {
            h.push(&i.to_string());
        }
        assert_eq!(h.sent.len(), MAX);
        assert_eq!(h.sent[0], "5");
        h.clear();
        assert!(h.is_empty());
    }
}
