//! `/focus`: a timed stretch of focused work. The character works alongside
//! you (its work animation), notifications hold off (as in quiet mode, but
//! only for the session), and at the end it celebrates and the session goes
//! in the journal, which the end-of-day digest picks up.

use std::time::Duration;

/// Longest focus session.
pub const MAX_MINUTES: u32 = 240;
/// `/focus` with no length.
pub const DEFAULT_MINUTES: u32 = 25;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Status,
    Stop,
    Start { minutes: u32, label: String },
}

/// Parse the text after `/focus`: "", "stop", "25", "25m", "1h", "1h30m",
/// "45 review the PR", "write the report" (default length).
pub fn parse(rest: &str) -> Result<Request, String> {
    let rest = rest.trim();
    if rest.eq_ignore_ascii_case("status") {
        return Ok(Request::Status);
    }
    if ["stop", "end", "done", "cancel"]
        .iter()
        .any(|w| rest.eq_ignore_ascii_case(w))
    {
        return Ok(Request::Stop);
    }
    if rest.is_empty() {
        return Ok(Request::Status);
    }
    let (first, tail) = match rest.find(char::is_whitespace) {
        Some(i) => (&rest[..i], rest[i..].trim()),
        None => (rest, ""),
    };
    let (minutes, label) = match length(first) {
        Some(m) => (m, tail),
        None if first.chars().next().is_some_and(|c| c.is_ascii_digit()) => {
            return Err("How long? Try `/focus 25`, `/focus 45m` or `/focus 1h30m`.".into())
        }
        None => (DEFAULT_MINUTES, rest),
    };
    if minutes == 0 || minutes > MAX_MINUTES {
        return Err(format!("A focus session is 1 to {MAX_MINUTES} minutes."));
    }
    let label: String = label
        .chars()
        .filter(|c| !c.is_control())
        .take(120)
        .collect();
    Ok(Request::Start {
        minutes,
        label: label.trim().to_string(),
    })
}

/// "25", "25m", "25min", "1h", "1h30", "1h30m", "90m" -> minutes.
fn length(w: &str) -> Option<u32> {
    let w = w.to_ascii_lowercase();
    let w = w
        .strip_suffix("min")
        .or_else(|| w.strip_suffix("m"))
        .unwrap_or(&w);
    if let Some((h, m)) = w.split_once('h') {
        let h: u32 = h.parse().ok()?;
        let m: u32 = if m.is_empty() { 0 } else { m.parse().ok()? };
        return h.checked_mul(60)?.checked_add(m);
    }
    w.parse().ok()
}

/// A focus session in progress.
#[derive(Debug, Clone)]
pub struct Session {
    pub label: String,
    pub minutes: u32,
    pub started: std::time::Instant,
}

impl Session {
    pub fn length(&self) -> Duration {
        Duration::from_secs(u64::from(self.minutes) * 60)
    }

    pub fn left(&self) -> Duration {
        self.length().saturating_sub(self.started.elapsed())
    }

    /// "the report" or "focus".
    pub fn what(&self) -> String {
        if self.label.is_empty() {
            "focus".into()
        } else {
            format!("\"{}\"", self.label)
        }
    }

    /// The journal line for a session that ran `spent`.
    pub fn journal_text(&self, spent: Duration, finished: bool) -> String {
        let mins = (spent.as_secs() / 60).max(1);
        let label = if self.label.is_empty() {
            String::new()
        } else {
            format!(": {}", self.label)
        };
        if finished {
            format!("Focus session, {mins} min{label}")
        } else {
            format!(
                "Focus session, {mins} of {} min (stopped early){label}",
                self.minutes
            )
        }
    }
}

/// "12 min" / "1 h 5 min" / "40 s".
pub fn human(d: Duration) -> String {
    let s = d.as_secs();
    if s < 60 {
        return format!("{s} s");
    }
    let m = s.div_ceil(60);
    if m < 60 {
        format!("{m} min")
    } else if m.is_multiple_of(60) {
        format!("{} h", m / 60)
    } else {
        format!("{} h {} min", m / 60, m % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(m: u32, l: &str) -> Result<Request, String> {
        Ok(Request::Start {
            minutes: m,
            label: l.into(),
        })
    }

    #[test]
    fn parses_lengths_and_labels() {
        assert_eq!(parse(""), Ok(Request::Status));
        assert_eq!(parse("stop"), Ok(Request::Stop));
        assert_eq!(parse("25"), start(25, ""));
        assert_eq!(parse("45m review the PR"), start(45, "review the PR"));
        assert_eq!(parse("1h30m"), start(90, ""));
        assert_eq!(parse("2h"), start(120, ""));
        assert_eq!(parse("write the report"), start(25, "write the report"));
        assert!(parse("0").is_err());
        assert!(parse("300").is_err());
        assert!(parse("25x").is_err());
    }

    #[test]
    fn journal_lines() {
        let s = Session {
            label: "report".into(),
            minutes: 25,
            started: std::time::Instant::now(),
        };
        assert_eq!(
            s.journal_text(Duration::from_secs(25 * 60), true),
            "Focus session, 25 min: report"
        );
        assert_eq!(
            s.journal_text(Duration::from_secs(10), false),
            "Focus session, 1 of 25 min (stopped early): report"
        );
        assert_eq!(human(Duration::from_secs(65 * 60)), "1 h 5 min");
        assert_eq!(human(Duration::from_secs(90)), "2 min");
    }
}
