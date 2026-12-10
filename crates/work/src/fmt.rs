//! Markdown helpers for the chat bubble.

use crate::when::{fmt_due, is_overdue};
use jiff::tz::TimeZone;
use jiff::Timestamp;
use littleguy_store::{Priority, Task, TaskStatus};

/// Escape text for inline Markdown so a title like `**x** [y](z)` shows as
/// typed. Newlines become spaces (list items stay one line).
pub fn md(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for c in text.chars() {
        match c {
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '#' | '~' | '|' | '!' => {
                out.push('\\');
                out.push(c);
            }
            '\r' | '\n' | '\t' => out.push(' '),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Shorten to `max` characters with an ellipsis.
pub fn clip(text: &str, max: usize) -> String {
    let one_line: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() <= max {
        one_line
    } else {
        let mut s: String = one_line.chars().take(max.saturating_sub(1)).collect();
        s.push('…');
        s
    }
}

/// One bubble line for a task: `#3 Title · due Fri 18 Dec · high`.
pub fn task_line(t: &Task, now: Timestamp, tz: &TimeZone) -> String {
    let mut s = format!("**#{}** {}", t.seq, md(&clip(&t.title, 120)));
    if let Some(d) = t.due {
        if t.status.is_active() && is_overdue(d, now, tz) {
            s.push_str(&format!(" · _overdue, {}_", fmt_due(d, now, tz)));
        } else {
            s.push_str(&format!(" · _due {}_", fmt_due(d, now, tz)));
        }
    }
    match t.priority {
        Priority::High => s.push_str(" · high"),
        Priority::Urgent => s.push_str(" · **urgent**"),
        Priority::Low => s.push_str(" · low"),
        Priority::Normal => {}
    }
    match t.status {
        TaskStatus::InProgress => s.push_str(" · in progress"),
        TaskStatus::Blocked => s.push_str(" · blocked"),
        TaskStatus::Done => s.push_str(" · done"),
        TaskStatus::Cancelled => s.push_str(" · cancelled"),
        TaskStatus::Open => {}
    }
    if !t.tags.is_empty() {
        let tags: Vec<String> = t.tags.iter().map(|g| format!("\\#{}", md(g))).collect();
        s.push_str(&format!(" · {}", tags.join(" ")));
    }
    s
}

/// "1 task" / "3 tasks".
pub fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// Minutes as "1 h 05 min" / "25 min".
pub fn duration(ms: i64) -> String {
    let mins = (ms.max(0) + 30_000) / 60_000;
    if mins >= 60 {
        format!("{} h {:02} min", mins / 60, mins % 60)
    } else {
        format!("{mins} min")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_markdown() {
        assert_eq!(md("**x** [y](z)\nnext"), "\\*\\*x\\*\\* \\[y\\](z) next");
        assert_eq!(md("<b>#1</b>"), "\\<b\\>\\#1\\</b\\>");
        assert_eq!(clip("a  b\nc", 10), "a b c");
        assert_eq!(clip("abcdefghij", 5), "abcd…");
        assert_eq!(duration(65 * 60_000), "1 h 05 min");
        assert_eq!(duration(29_000), "0 min");
    }
}
