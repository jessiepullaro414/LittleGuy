//! `/remind`: say something at a time. Reminders are kept in the database's
//! settings, so they outlast a restart; one that came due while the app was
//! closed or the computer asleep is said as soon as it is back.

use littleguy_work::jiff::tz::TimeZone;
use littleguy_work::jiff::Timestamp;
use littleguy_work::{fmt, when};

/// The setting they are kept in: a line each, `unix ms<TAB>text`.
pub const SETTING: &str = "reminders";
const MAX: usize = 50;
const MAX_CHARS: usize = 200;
const HOW: &str =
    "Try `/remind 10m check the oven`, `/remind 3pm call Sam` or `/remind tomorrow at 9am stand-up`.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reminder {
    pub at_ms: i64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    List,
    /// Drop the nth of the list (from 1).
    Cancel(usize),
    Clear,
    Add(Reminder),
}

/// Parse the text after `/remind`.
pub fn parse(rest: &str, now: Timestamp, tz: &TimeZone) -> Result<Request, String> {
    let words: Vec<&str> = rest.split_whitespace().collect();
    let first = words.first().map(|w| w.to_ascii_lowercase());
    match (first.as_deref(), words.get(1).copied()) {
        (None, _) | (Some("list"), None) => return Ok(Request::List),
        (Some("clear"), None) => return Ok(Request::Clear),
        (Some("cancel" | "stop" | "delete"), Some(n)) if words.len() == 2 => {
            if n.eq_ignore_ascii_case("all") {
                return Ok(Request::Clear);
            }
            if let Ok(n @ 1..) = n.trim_start_matches('#').parse() {
                return Ok(Request::Cancel(n));
            }
        }
        _ => {}
    }
    let words = match first.as_deref() {
        Some("me") => &words[1..],
        _ => &words[..],
    };
    let mut date_only = false;
    // The time comes first ("10m check the oven"), or last ("check the oven
    // in 10 minutes"); the most words that read as a time are the time.
    for front in [true, false] {
        for k in (1..=words.len().min(5)).rev() {
            let (time, what) = if front {
                words.split_at(k)
            } else {
                let (what, time) = words.split_at(words.len() - k);
                (time, what)
            };
            let at_ms = match moment(time, now, tz) {
                Moment::At(ms) => ms,
                Moment::Day => {
                    date_only = true;
                    continue;
                }
                Moment::No => continue,
            };
            if at_ms <= now.as_millisecond() {
                return Err("That time has already passed.".into());
            }
            let what = match what.first() {
                Some(w) if w.eq_ignore_ascii_case("to") || w.eq_ignore_ascii_case("that") => {
                    &what[1..]
                }
                _ => what,
            };
            return Ok(Request::Add(Reminder {
                at_ms,
                text: clean(&what.join(" ")),
            }));
        }
    }
    Err(if date_only {
        format!("At what time? {HOW}")
    } else {
        format!("When? {HOW}")
    })
}

enum Moment {
    At(i64),
    /// A day, but no time.
    Day,
    No,
}

fn moment(words: &[&str], now: Timestamp, tz: &TimeZone) -> Moment {
    let lower: Vec<String> = words.iter().map(|w| w.to_ascii_lowercase()).collect();
    let w: Vec<&str> = lower.iter().map(String::as_str).collect();
    let length = match w.as_slice() {
        ["in", rest @ ..] => span(rest),
        rest => span(rest),
    };
    if let Some(secs) = length {
        return Moment::At(now.as_millisecond().saturating_add(secs * 1000));
    }
    match when::parse_when(&w.join(" "), now, tz) {
        Ok(x) if x.due.is_date => Moment::Day,
        Ok(x) => {
            // A time of day with no day, gone by already: tomorrow's.
            let has_a_day = w.iter().any(|w| !time_word(w));
            if !x.in_past || has_a_day {
                return Moment::At(x.due.ms);
            }
            let tomorrow = format!("tomorrow at {}", w.join(" ").trim_start_matches("at "));
            match when::parse_when(&tomorrow, now, tz) {
                Ok(t) if !t.due.is_date => Moment::At(t.due.ms),
                _ => Moment::At(x.due.ms),
            }
        }
        Err(_) => Moment::No,
    }
}

/// "at", "3pm", "15:00", "noon": part of a time of day, not a date.
fn time_word(w: &str) -> bool {
    let clock = w.len() <= 7 && !w.contains('-') && w.starts_with(|c: char| c.is_ascii_digit());
    clock || matches!(w, "at" | "am" | "pm" | "noon")
}

/// A length of time in seconds: "10m", "1h30m", "45s", "10 minutes",
/// "an hour", "half an hour". A bare number is not one.
fn span(w: &[&str]) -> Option<i64> {
    let unit = |u: &str| match u {
        "s" | "sec" | "secs" | "second" | "seconds" => Some(1),
        "m" | "min" | "mins" | "minute" | "minutes" => Some(60),
        "h" | "hr" | "hrs" | "hour" | "hours" => Some(3600),
        _ => None,
    };
    let secs = match w {
        ["a" | "an", u] => unit(u)?,
        ["half", "an", "hour"] => 1800,
        [n, u] if unit(u).is_some() => n.parse::<i64>().ok()?.checked_mul(unit(u)?)?,
        [one] => {
            let (mut total, mut rest) = (0i64, *one);
            while !rest.is_empty() {
                let digits = rest.find(|c: char| !c.is_ascii_digit())?;
                let n: i64 = rest[..digits].parse().ok()?;
                rest = &rest[digits..];
                let end = rest
                    .find(|c: char| c.is_ascii_digit())
                    .unwrap_or(rest.len());
                total = total.checked_add(n.checked_mul(unit(&rest[..end])?)?)?;
                rest = &rest[end..];
            }
            total
        }
        _ => return None,
    };
    // Up to a year.
    (1..=366 * 24 * 3600).contains(&secs).then_some(secs)
}

fn clean(text: &str) -> String {
    let t: String = text.chars().filter(|c| !c.is_control()).collect();
    let t = t.trim();
    if t.chars().count() <= MAX_CHARS {
        return t.to_string();
    }
    let mut short: String = t.chars().take(MAX_CHARS - 1).collect();
    short.push('\u{2026}');
    short
}

/// The reminders that are set, soonest first.
#[derive(Debug, Default)]
pub struct Reminders(Vec<Reminder>);

impl Reminders {
    pub fn load(saved: &str) -> Self {
        let mut all: Vec<Reminder> = saved
            .lines()
            .filter_map(|l| {
                let (ms, text) = l.split_once('\t')?;
                Some(Reminder {
                    at_ms: ms.parse().ok()?,
                    text: clean(text),
                })
            })
            .take(MAX)
            .collect();
        all.sort_by_key(|r| r.at_ms);
        Reminders(all)
    }

    pub fn save(&self) -> String {
        let lines: Vec<String> = self
            .0
            .iter()
            .map(|r| format!("{}\t{}", r.at_ms, r.text))
            .collect();
        lines.join("\n")
    }

    /// When the next one is due.
    pub fn next_ms(&self) -> Option<i64> {
        self.0.first().map(|r| r.at_ms)
    }

    /// Remove and return those that are due.
    pub fn take_due(&mut self, now_ms: i64) -> Vec<Reminder> {
        let n = self.0.partition_point(|r| r.at_ms <= now_ms);
        self.0.drain(..n).collect()
    }

    /// Do what was asked; the reply.
    pub fn handle(
        &mut self,
        req: Request,
        now: Timestamp,
        tz: &TimeZone,
    ) -> Result<String, String> {
        let at = |ms: i64| {
            let due = littleguy_store::Due { ms, is_date: false };
            when::fmt_due(due, now, tz)
        };
        match req {
            Request::List if self.0.is_empty() => Ok(format!("No reminders set. {HOW}")),
            Request::List => {
                let mut s = String::from("**Reminders**\n\n");
                for (i, r) in self.0.iter().enumerate() {
                    s.push_str(&format!("{}. {}: {}\n", i + 1, at(r.at_ms), what(r)));
                }
                s.push_str("\n`/remind cancel 1` drops one.");
                Ok(s)
            }
            Request::Cancel(n) if (1..=self.0.len()).contains(&n) => {
                let r = self.0.remove(n - 1);
                Ok(format!("Dropped the reminder: {}", what(&r)))
            }
            Request::Cancel(_) => {
                Err("There's no reminder with that number. `/remind` lists them.".into())
            }
            Request::Clear => {
                let n = self.0.len();
                self.0.clear();
                Ok(match n {
                    0 => "No reminders to drop.".into(),
                    1 => "Dropped the reminder.".into(),
                    n => format!("Dropped {n} reminders."),
                })
            }
            Request::Add(_) if self.0.len() >= MAX => {
                Err(format!("That's {MAX} reminders already."))
            }
            Request::Add(r) => {
                let left = (r.at_ms - now.as_millisecond()).max(0) / 1000;
                let when = match left {
                    0..=90 => format!("in {left} seconds"),
                    91..=5400 => format!("in {} minutes ({})", (left + 30) / 60, at(r.at_ms)),
                    _ => at(r.at_ms),
                };
                let reply = format!("I'll remind you {when}: {}", what(&r));
                self.0.push(r);
                self.0.sort_by_key(|r| r.at_ms);
                Ok(reply)
            }
        }
    }
}

/// What a reminder says, for the chat.
pub fn what(r: &Reminder) -> String {
    if r.text.is_empty() {
        "time's up".into()
    } else {
        fmt::md(&r.text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use littleguy_work::jiff::civil::date;

    /// Thursday 10 December 2026, 14:00.
    fn now() -> Timestamp {
        date(2026, 12, 10)
            .at(14, 0, 0, 0)
            .to_zoned_datetime(TimeZone::UTC)
            .unwrap()
            .timestamp()
    }

    /// Seconds from now, and what to say.
    fn add(rest: &str) -> (i64, String) {
        match parse(rest, now(), &TimeZone::UTC) {
            Ok(Request::Add(r)) => ((r.at_ms - now().as_millisecond()) / 1000, r.text),
            x => panic!("{rest}: {x:?}"),
        }
    }

    #[test]
    fn lengths_of_time() {
        for (text, secs) in [
            ("10m check the oven", 600),
            ("45s check the oven", 45),
            ("1h30m check the oven", 5400),
            ("2 hours check the oven", 7200),
            ("in 10 minutes check the oven", 600),
            ("me in 10 min to check the oven", 600),
            ("check the oven in 10 minutes", 600),
            ("check the oven in an hour", 3600),
            ("half an hour check the oven", 1800),
        ] {
            assert_eq!(add(text), (secs, "check the oven".to_string()), "{text}");
        }
        assert_eq!(add("10m"), (600, String::new()));
        // A number in the text is not a time.
        assert_eq!(add("10m call 3 people"), (600, "call 3 people".into()));
    }

    #[test]
    fn times_of_day() {
        assert_eq!(add("3pm call Sam"), (3600, "call Sam".into()));
        assert_eq!(add("at 15:30 call Sam"), (5400, "call Sam".into()));
        assert_eq!(add("call Sam at 3pm"), (3600, "call Sam".into()));
        // Gone by today, so it is tomorrow's.
        assert_eq!(add("9am stand-up"), (19 * 3600, "stand-up".into()));
        assert_eq!(
            add("tomorrow at 9am stand-up"),
            (19 * 3600, "stand-up".into())
        );
        let err = |t: &str| parse(t, now(), &TimeZone::UTC).unwrap_err();
        assert!(err("tomorrow stand-up").starts_with("At what time?"));
        assert!(err("call Sam").starts_with("When?"));
        // A day that was named is kept to.
        assert!(err("today at 9am stand-up").contains("passed"));
        assert!(err("2026-12-01 at 9am stand-up").contains("passed"));
    }

    #[test]
    fn listing_and_cancelling() {
        let tz = TimeZone::UTC;
        let mut r = Reminders::default();
        let run =
            |r: &mut Reminders, t: &str| parse(t, now(), &tz).and_then(|q| r.handle(q, now(), &tz));
        assert!(run(&mut r, "").unwrap().contains("No reminders"));
        assert!(run(&mut r, "20m second *one*")
            .unwrap()
            .contains("in 20 minutes (today 14:20)"));
        run(&mut r, "10m first").unwrap();
        let list = run(&mut r, "list").unwrap();
        assert!(list.contains("1. today 14:10: first"), "{list}");
        assert!(list.contains(r"2. today 14:20: second \*one\*"), "{list}");
        let mut again = Reminders::load(&r.save());
        assert_eq!(again.0, r.0);
        let t = now().as_millisecond();
        assert!(again.take_due(t).is_empty());
        assert_eq!(again.take_due(t + 600_000)[0].text, "first");
        assert_eq!(again.next_ms(), Some(t + 1_200_000));
        assert!(run(&mut r, "cancel 3").is_err());
        assert!(run(&mut r, "cancel 1").unwrap().contains("first"));
        assert!(run(&mut r, "cancel all").unwrap().contains("Dropped"));
        assert_eq!(r.next_ms(), None);
        assert_eq!(Reminders::load("junk\nx\ty\n5\tok\n").0.len(), 1);
    }

    #[test]
    fn no_more_than_the_limit() {
        let tz = TimeZone::UTC;
        let mut r = Reminders::default();
        for i in 0..MAX {
            let q = parse(&format!("{}m x", i + 1), now(), &tz).unwrap();
            r.handle(q, now(), &tz).unwrap();
        }
        let q = parse("5m x", now(), &tz).unwrap();
        assert!(r.handle(q, now(), &tz).is_err());
    }
}
