//! Due-date phrases (`<when>`) and local-time helpers.
//!
//! Grammar (case-insensitive, commas ignored):
//!
//! ```text
//! when  := "eod" | "in" N ("hour"|"hours"|"minute"|"minutes"|"min"|"mins")
//!        | [date] [["at"] time]          (at least one of the two)
//! date  := "today" | "tomorrow" | ["next" | "this"] weekday
//!        | "in" N ("day"|"days"|"week"|"weeks")
//!        | YYYY-MM-DD | month D[th] [YYYY] | D[th] month [YYYY]
//!        | YYYY-MM-DDTHH:MM
//! time  := H[:MM] ("am"|"pm") | HH:MM (two-digit hour, 24 h) | "noon"
//! ```
//!
//! Meaning, fixed rather than guessed:
//! - a weekday (also "next friday", "this friday") is the next such day
//!   after today, 1 to 7 days ahead, never today;
//! - "dec 12" is this year's, or next year's if this year's has passed;
//! - "eod" is today at 17:00;
//! - a time with no date is today;
//! - a date with no time is a whole-day due.
//!
//! Refused with an explanation: numeric dates like 3/4 (day or month first?),
//! "3:00" or "at 3" without am/pm, "midnight", "next week", local times that
//! do not exist or happen twice on a daylight-saving change.

use jiff::civil::{Date, DateTime, Weekday};
use jiff::tz::{AmbiguousOffset, TimeZone};
use jiff::{Timestamp, ToSpan};
use littleguy_store::Due;

/// Hour used for "eod".
pub const EOD_HOUR: i8 = 17;

/// A parsed `<when>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct When {
    /// The due value to store.
    pub due: Due,
    /// It is already in the past (allowed, but worth saying).
    pub in_past: bool,
}

/// Local calendar date of an instant.
pub fn local_date(now: Timestamp, tz: &TimeZone) -> Date {
    tz.to_datetime(now).date()
}

/// The instant a local day starts (handles days that start at 01:00).
pub fn start_of_day_ms(date: Date, tz: &TimeZone) -> i64 {
    date.to_zoned_datetime(tz.clone())
        .map(|z| z.timestamp().as_millisecond())
        .unwrap_or(i64::MAX)
}

/// Add days to a date, saturating at the calendar's ends.
pub fn add_days(date: Date, days: i64) -> Date {
    date.checked_add(days.days()).unwrap_or(date)
}

/// Whole-day due values are stored as the civil date at 00:00 UTC.
pub fn date_due(date: Date) -> Due {
    let ms = date
        .to_zoned_datetime(TimeZone::UTC)
        .map(|z| z.timestamp().as_millisecond())
        .unwrap_or(0);
    Due { ms, is_date: true }
}

/// The local calendar date a due falls on.
pub fn due_date(due: Due, tz: &TimeZone) -> Date {
    let ts = Timestamp::from_millisecond(due.ms).unwrap_or(Timestamp::UNIX_EPOCH);
    if due.is_date {
        TimeZone::UTC.to_datetime(ts).date()
    } else {
        tz.to_datetime(ts).date()
    }
}

/// A sortable instant for a due: a whole day sorts at the end of that day.
pub fn due_sort_ms(due: Due, tz: &TimeZone) -> i64 {
    if due.is_date {
        start_of_day_ms(add_days(due_date(due, tz), 1), tz) - 1
    } else {
        due.ms
    }
}

/// Is the due before `now` (a whole day is overdue from the next day on)?
pub fn is_overdue(due: Due, now: Timestamp, tz: &TimeZone) -> bool {
    if due.is_date {
        due_date(due, tz) < local_date(now, tz)
    } else {
        due.ms < now.as_millisecond()
    }
}

fn weekday_short(w: Weekday) -> &'static str {
    match w {
        Weekday::Monday => "Mon",
        Weekday::Tuesday => "Tue",
        Weekday::Wednesday => "Wed",
        Weekday::Thursday => "Thu",
        Weekday::Friday => "Fri",
        Weekday::Saturday => "Sat",
        Weekday::Sunday => "Sun",
    }
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// "Fri 18 Dec", with the year when it is not `today`'s.
pub fn fmt_date(date: Date, today: Date) -> String {
    let mut s = format!(
        "{} {} {}",
        weekday_short(date.weekday()),
        date.day(),
        MONTHS[usize::try_from(date.month() - 1).unwrap_or(0)]
    );
    if date.year() != today.year() {
        s.push_str(&format!(" {}", date.year()));
    }
    s
}

/// "today", "tomorrow", "yesterday" or [`fmt_date`].
pub fn fmt_day(date: Date, today: Date) -> String {
    if date == today {
        "today".into()
    } else if date == add_days(today, 1) {
        "tomorrow".into()
    } else if date == add_days(today, -1) {
        "yesterday".into()
    } else {
        fmt_date(date, today)
    }
}

/// A due for display: "today", "Fri 18 Dec", "tomorrow 15:00".
pub fn fmt_due(due: Due, now: Timestamp, tz: &TimeZone) -> String {
    let today = local_date(now, tz);
    let day = fmt_day(due_date(due, tz), today);
    if due.is_date {
        day
    } else {
        let t = Timestamp::from_millisecond(due.ms).unwrap_or(Timestamp::UNIX_EPOCH);
        let dt = tz.to_datetime(t);
        format!("{day} {:02}:{:02}", dt.hour(), dt.minute())
    }
}

/// ISO form for tool output: "2026-12-18" or "2026-12-18T15:00" (local).
pub fn iso_due(due: Due, tz: &TimeZone) -> String {
    if due.is_date {
        due_date(due, tz).to_string()
    } else {
        iso_local(due.ms, tz)
    }
}

/// Local "YYYY-MM-DDTHH:MM" for an instant.
pub fn iso_local(ms: i64, tz: &TimeZone) -> String {
    let t = Timestamp::from_millisecond(ms).unwrap_or(Timestamp::UNIX_EPOCH);
    let dt = tz.to_datetime(t);
    format!("{}T{:02}:{:02}", dt.date(), dt.hour(), dt.minute())
}

/// Local "HH:MM" for an instant.
pub fn hhmm(ms: i64, tz: &TimeZone) -> String {
    let t = Timestamp::from_millisecond(ms).unwrap_or(Timestamp::UNIX_EPOCH);
    let dt = tz.to_datetime(t);
    format!("{:02}:{:02}", dt.hour(), dt.minute())
}

fn weekday(word: &str) -> Option<Weekday> {
    Some(match word {
        "mon" | "monday" => Weekday::Monday,
        "tue" | "tues" | "tuesday" => Weekday::Tuesday,
        "wed" | "weds" | "wednesday" => Weekday::Wednesday,
        "thu" | "thur" | "thurs" | "thursday" => Weekday::Thursday,
        "fri" | "friday" => Weekday::Friday,
        "sat" | "saturday" => Weekday::Saturday,
        "sun" | "sunday" => Weekday::Sunday,
        _ => return None,
    })
}

fn month(word: &str) -> Option<i8> {
    const NAMES: [&[&str]; 12] = [
        &["jan", "january"],
        &["feb", "february"],
        &["mar", "march"],
        &["apr", "april"],
        &["may"],
        &["jun", "june"],
        &["jul", "july"],
        &["aug", "august"],
        &["sep", "sept", "september"],
        &["oct", "october"],
        &["nov", "november"],
        &["dec", "december"],
    ];
    NAMES
        .iter()
        .position(|names| names.contains(&word))
        .and_then(|i| i8::try_from(i + 1).ok())
}

/// "12", "12th", "1st" -> day number.
fn day_number(word: &str) -> Option<i8> {
    let digits = word
        .strip_suffix("st")
        .or_else(|| word.strip_suffix("nd"))
        .or_else(|| word.strip_suffix("rd"))
        .or_else(|| word.strip_suffix("th"))
        .unwrap_or(word);
    if digits.is_empty() || digits.len() > 2 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok().filter(|d| (1..=31).contains(d))
}

fn year_number(word: &str) -> Option<i16> {
    (word.len() == 4 && word.bytes().all(|b| b.is_ascii_digit()))
        .then(|| word.parse().ok())
        .flatten()
}

fn make_date(y: i16, m: i8, d: i8) -> Result<Date, String> {
    Date::new(y, m, d).map_err(|_| {
        format!(
            "There is no {} {} {y}.",
            d,
            MONTHS[usize::try_from(m - 1).unwrap_or(0)]
        )
    })
}

/// "2026-12-12" (strict).
pub fn parse_iso_date(s: &str) -> Option<Result<Date, String>> {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let y = s[0..4].parse::<i16>().ok()?;
    let m = s[5..7].parse::<i8>().ok()?;
    let d = s[8..10].parse::<i8>().ok()?;
    if !(1..=12).contains(&m) {
        return Some(Err(format!("{s}: there is no month {m}.")));
    }
    Some(make_date(y, m, d))
}

/// Parse a time-of-day expression from the start of `words`; returns
/// (hour, minute, words used).
fn parse_time(words: &[&str]) -> Result<Option<(i8, i8, usize)>, String> {
    let Some(&w) = words.first() else {
        return Ok(None);
    };
    if w == "noon" {
        return Ok(Some((12, 0, 1)));
    }
    if w == "midnight" {
        return Err(
            "\"midnight\" is ambiguous (start or end of the day?). Try 23:59 or a date with no time."
                .into(),
        );
    }
    // "3pm", "3:30pm", or "3" "pm".
    let (body, suffix, used) = if let Some(b) = w.strip_suffix("am") {
        (b, Some(false), 1)
    } else if let Some(b) = w.strip_suffix("pm") {
        (b, Some(true), 1)
    } else {
        match words.get(1) {
            Some(&"am") => (w, Some(false), 2),
            Some(&"pm") => (w, Some(true), 2),
            _ => (w, None, 1),
        }
    };
    let (h_str, m_str) = match body.split_once(':') {
        Some((h, m)) => (h, Some(m)),
        None => (body, None),
    };
    if h_str.is_empty() || h_str.len() > 2 || !h_str.bytes().all(|b| b.is_ascii_digit()) {
        return Ok(None);
    }
    let h: i8 = h_str
        .parse()
        .map_err(|_| format!("Can't read \"{w}\" as a time."))?;
    let m: i8 = match m_str {
        Some(m) if m.len() == 2 && m.bytes().all(|b| b.is_ascii_digit()) => m
            .parse()
            .map_err(|_| format!("Can't read \"{w}\" as a time."))?,
        Some(_) => return Err(format!("Can't read \"{w}\" as a time. Try 3pm or 15:00.")),
        None => 0,
    };
    if m > 59 {
        return Err(format!("\"{w}\": minutes go up to 59."));
    }
    match suffix {
        Some(pm) => {
            if !(1..=12).contains(&h) {
                return Err(format!("\"{w}\": with am/pm the hour is 1 to 12."));
            }
            let h24 = match (h, pm) {
                (12, false) => 0,
                (12, true) => 12,
                (h, false) => h,
                (h, true) => h + 12,
            };
            Ok(Some((h24, m, used)))
        }
        None => {
            if m_str.is_none() {
                // A bare number: "at 3".
                return Err(format!(
                    "Is \"{w}\" am or pm? Try {w}pm, {w}am or {:02}:00.",
                    h.min(23)
                ));
            }
            if h_str.len() != 2 {
                return Err(format!(
                    "Is \"{w}\" morning or afternoon? Try {w}am, {w}pm or a two-digit 24-hour time like {:02}:{:02}.",
                    h.min(23), m
                ));
            }
            if h > 23 {
                return Err(format!("\"{w}\": hours go up to 23."));
            }
            Ok(Some((h, m, 1)))
        }
    }
}

fn number(word: &str) -> Option<i64> {
    match word {
        "a" | "an" | "one" => Some(1),
        "two" => Some(2),
        "three" => Some(3),
        _ => word.parse().ok().filter(|n: &i64| (0..=3650).contains(n)),
    }
}

fn local_instant(date: Date, h: i8, m: i8, tz: &TimeZone) -> Result<i64, String> {
    let dt: DateTime = date.at(h, m, 0, 0);
    let amb = tz.to_ambiguous_timestamp(dt);
    match amb.offset() {
        AmbiguousOffset::Unambiguous { .. } => amb
            .compatible()
            .map(Timestamp::as_millisecond)
            .map_err(|e| e.to_string()),
        AmbiguousOffset::Gap { .. } => Err(format!(
            "{h:02}:{m:02} doesn't exist on {date}: the clocks go forward then. Pick another time."
        )),
        AmbiguousOffset::Fold { .. } => Err(format!(
            "{h:02}:{m:02} happens twice on {date}: the clocks go back then. Pick another time."
        )),
    }
}

/// Parse a `<when>` phrase relative to `now` in `tz`. Never guesses: input
/// that could mean two things, or that isn't understood, is an `Err` with a
/// message for the user.
pub fn parse_when(text: &str, now: Timestamp, tz: &TimeZone) -> Result<When, String> {
    let lower = text.trim().to_lowercase().replace(',', " ");
    let words: Vec<&str> = lower.split_whitespace().collect();
    if words.is_empty() {
        return Err("When is it due? Try today, fri, dec 12 or 2026-12-12.".into());
    }
    let today = local_date(now, tz);
    let finish = |due: Due| {
        let in_past = if due.is_date {
            due_date(due, tz) < today
        } else {
            due.ms < now.as_millisecond()
        };
        Ok(When { due, in_past })
    };
    let hint = "Try today, tomorrow, fri, next mon, in 3 days, dec 12, 2026-12-12, eod, optionally with \"at 3pm\" or \"15:00\".";

    // Whole-phrase forms.
    match words.as_slice() {
        ["eod"] => {
            return finish(Due {
                ms: local_instant(today, EOD_HOUR, 0, tz)?,
                is_date: false,
            })
        }
        ["in", n, unit]
            if matches!(
                *unit,
                "hour" | "hours" | "hr" | "hrs" | "minute" | "minutes" | "min" | "mins"
            ) =>
        {
            let n = number(n).ok_or_else(|| format!("\"{n}\" isn't a number I can use."))?;
            let mins = if unit.starts_with('h') { n * 60 } else { n };
            let ms = now.as_millisecond() + mins * 60_000;
            return finish(Due { ms, is_date: false });
        }
        ["next", "week" | "month" | "year"]
        | ["this", "week" | "weekend" | "month"]
        | ["weekend"] => {
            return Err(format!(
                "\"{}\" isn't one day. Name a day, like next mon or dec 12.",
                text.trim()
            ))
        }
        _ => {}
    }

    // ISO date with time: 2026-12-12T15:00
    if words.len() == 1 && words[0].len() == 16 && words[0].as_bytes()[10] == b't' {
        let (d, t) = words[0].split_at(10);
        if let Some(date) = parse_iso_date(d) {
            let date = date?;
            return match parse_time(&[&t[1..]])? {
                Some((h, m, _)) => finish(Due {
                    ms: local_instant(date, h, m, tz)?,
                    is_date: false,
                }),
                None => Err(format!("Can't read the time in \"{}\".", words[0])),
            };
        }
    }

    // Date part.
    let mut i = 0;
    let mut date: Option<Date> = None;
    let w0 = words[0];
    if w0.contains('/') {
        return Err(format!(
            "\"{w0}\" could be day/month or month/day. Write it as 2026-12-12 or dec 12."
        ));
    }
    if w0 == "today" {
        date = Some(today);
        i = 1;
    } else if w0 == "tomorrow" || w0 == "tmrw" {
        date = Some(add_days(today, 1));
        i = 1;
    } else if let Some(r) = parse_iso_date(w0) {
        date = Some(r?);
        i = 1;
    } else if (w0 == "next" || w0 == "this") && words.get(1).and_then(|w| weekday(w)).is_some() {
        let wd = weekday(words[1]).unwrap_or(Weekday::Monday);
        date = Some(next_weekday(today, wd));
        i = 2;
    } else if let Some(wd) = weekday(w0) {
        date = Some(next_weekday(today, wd));
        i = 1;
    } else if w0 == "in" {
        let n = words
            .get(1)
            .and_then(|w| number(w))
            .ok_or_else(|| format!("\"{}\": in how many days? {hint}", text.trim()))?;
        let days = match words.get(2).copied() {
            Some("day" | "days") => n,
            Some("week" | "weeks") => n * 7,
            _ => {
                return Err(format!(
                    "\"{}\": in how many days or weeks? {hint}",
                    text.trim()
                ))
            }
        };
        date = Some(add_days(today, days));
        i = 3;
    } else if let Some(m) = month(w0) {
        let d = words
            .get(1)
            .and_then(|w| day_number(w))
            .ok_or_else(|| format!("Which day of {w0}? Try {w0} 12."))?;
        i = 2;
        date = Some(month_day(
            m,
            d,
            words.get(2).and_then(|w| year_number(w)),
            today,
        )?);
        if words.get(2).and_then(|w| year_number(w)).is_some() {
            i = 3;
        }
    } else if let Some(d) = day_number(w0) {
        if let Some(m) = words.get(1).and_then(|w| month(w)) {
            i = 2;
            let y = words.get(2).and_then(|w| year_number(w));
            date = Some(month_day(m, d, y, today)?);
            if y.is_some() {
                i = 3;
            }
        }
    }

    // Time part.
    let mut rest = &words[i..];
    if rest.first() == Some(&"at") {
        rest = &rest[1..];
        if rest.is_empty() {
            return Err("At what time? Try at 3pm or at 15:00.".into());
        }
    }
    let time = parse_time(rest)?;
    let used = time.map_or(0, |(_, _, n)| n);
    if rest.len() > used {
        return Err(format!("I don't understand \"{}\". {hint}", text.trim()));
    }
    match (date, time) {
        (None, None) => Err(format!("I don't understand \"{}\". {hint}", text.trim())),
        (Some(d), None) => finish(date_due(d)),
        (d, Some((h, m, _))) => {
            let d = d.unwrap_or(today);
            finish(Due {
                ms: local_instant(d, h, m, tz)?,
                is_date: false,
            })
        }
    }
}

/// The next `wd` strictly after `today` (1..=7 days ahead).
pub fn next_weekday(today: Date, wd: Weekday) -> Date {
    let ahead = i64::from(today.weekday().until(wd));
    add_days(today, if ahead == 0 { 7 } else { ahead })
}

fn month_day(m: i8, d: i8, year: Option<i16>, today: Date) -> Result<Date, String> {
    if let Some(y) = year {
        return make_date(y, m, d);
    }
    // The next occurrence: this year's unless passed; Feb 29 waits for a
    // leap year.
    let first_err = make_date(today.year(), m, d).err();
    for y in today.year()..=today.year().saturating_add(8) {
        if let Ok(date) = Date::new(y, m, d) {
            if date >= today {
                return Ok(date);
            }
        }
    }
    Err(first_err.unwrap_or_else(|| "That date doesn't exist.".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    fn ny() -> TimeZone {
        TimeZone::get("America/New_York").unwrap()
    }

    /// Wed 2026-12-09 10:30 in New York.
    fn now() -> Timestamp {
        ny().to_ambiguous_timestamp(date(2026, 12, 9).at(10, 30, 0, 0))
            .compatible()
            .unwrap()
    }

    fn day(s: &str) -> Date {
        let w = parse_when(s, now(), &ny()).unwrap();
        assert!(w.due.is_date, "{s} should be a whole day");
        due_date(w.due, &ny())
    }

    fn at(s: &str) -> String {
        let w = parse_when(s, now(), &ny()).unwrap();
        assert!(!w.due.is_date, "{s} should have a time");
        iso_local(w.due.ms, &ny())
    }

    fn err(s: &str) -> String {
        parse_when(s, now(), &ny()).unwrap_err()
    }

    #[test]
    fn days() {
        assert_eq!(day("today"), date(2026, 12, 9));
        assert_eq!(day("Tomorrow"), date(2026, 12, 10));
        assert_eq!(day("fri"), date(2026, 12, 11));
        assert_eq!(day("friday"), date(2026, 12, 11));
        assert_eq!(day("next friday"), date(2026, 12, 11));
        assert_eq!(day("this fri"), date(2026, 12, 11));
        // Same weekday as today: a week ahead, never today.
        assert_eq!(day("wed"), date(2026, 12, 16));
        assert_eq!(day("mon"), date(2026, 12, 14));
        assert_eq!(day("in 3 days"), date(2026, 12, 12));
        assert_eq!(day("in 1 day"), date(2026, 12, 10));
        assert_eq!(day("in a week"), date(2026, 12, 16));
        assert_eq!(day("in 2 weeks"), date(2026, 12, 23));
        assert_eq!(day("2026-12-12"), date(2026, 12, 12));
        assert_eq!(day("dec 12"), date(2026, 12, 12));
        assert_eq!(day("December 12th"), date(2026, 12, 12));
        assert_eq!(day("12 dec"), date(2026, 12, 12));
        assert_eq!(day("dec 12, 2027"), date(2027, 12, 12));
        // Passed this year: next year's.
        assert_eq!(day("dec 1"), date(2027, 12, 1));
        assert_eq!(day("jan 5"), date(2027, 1, 5));
        assert_eq!(day("feb 29"), date(2028, 2, 29));
    }

    #[test]
    fn times() {
        assert_eq!(at("today at 3pm"), "2026-12-09T15:00");
        assert_eq!(at("at 3pm"), "2026-12-09T15:00");
        assert_eq!(at("3pm"), "2026-12-09T15:00");
        assert_eq!(at("3 pm"), "2026-12-09T15:00");
        assert_eq!(at("tomorrow 15:00"), "2026-12-10T15:00");
        assert_eq!(at("fri at 9:30am"), "2026-12-11T09:30");
        assert_eq!(at("dec 12 at 12am"), "2026-12-12T00:00");
        assert_eq!(at("dec 12 at noon"), "2026-12-12T12:00");
        assert_eq!(at("12pm"), "2026-12-09T12:00");
        assert_eq!(at("2026-12-12T08:05"), "2026-12-12T08:05");
        assert_eq!(at("2026-12-12 08:05"), "2026-12-12T08:05");
        assert_eq!(at("eod"), "2026-12-09T17:00");
        assert_eq!(at("in 2 hours"), "2026-12-09T12:30");
        assert_eq!(at("in 45 mins"), "2026-12-09T11:15");
        assert_eq!(at("in 3 days at 5pm"), "2026-12-12T17:00");
    }

    #[test]
    fn refuses_to_guess() {
        assert!(err("12/12").contains("day/month"));
        assert!(err("3/4").contains("day/month"));
        assert!(err("at 3").contains("am or pm"));
        assert!(err("fri 3:00").contains("morning or afternoon"));
        assert!(err("midnight").contains("ambiguous"));
        assert!(err("next week").contains("isn't one day"));
        assert!(err("soonish").contains("don't understand"));
        assert!(err("fri blah").contains("don't understand"));
        assert!(err("feb 30 2027").contains("no 30 Feb"));
        assert!(err("2026-13-01").contains("no month 13"));
        assert!(err("13pm").contains("1 to 12"));
        assert!(err("25:00").contains("up to 23"));
        assert!(err("dec").contains("Which day"));
        assert!(err("in days").contains("how many"));
        assert!(err("").contains("When"));
        assert!(err("at").contains("what time"));
    }

    #[test]
    fn past_is_flagged_not_refused() {
        let w = parse_when("today at 9am", now(), &ny()).unwrap();
        assert!(w.in_past);
        let w = parse_when("2026-12-01", now(), &ny()).unwrap();
        assert!(w.in_past);
        assert!(!parse_when("today", now(), &ny()).unwrap().in_past);
    }

    #[test]
    fn dst_edges() {
        // 2027-03-14: New York springs forward 02:00 -> 03:00.
        let n = ny()
            .to_ambiguous_timestamp(date(2027, 3, 13).at(12, 0, 0, 0))
            .compatible()
            .unwrap();
        let e = parse_when("tomorrow at 02:30", n, &ny()).unwrap_err();
        assert!(e.contains("doesn't exist"), "{e}");
        let w = parse_when("tomorrow at 03:30", n, &ny()).unwrap();
        assert_eq!(iso_local(w.due.ms, &ny()), "2027-03-14T03:30");
        // "in 1 day" across the change is the next calendar day, whole-day.
        let w = parse_when("in 1 day", n, &ny()).unwrap();
        assert_eq!(due_date(w.due, &ny()), date(2027, 3, 14));
        // "in 24 hours" is exact elapsed time: 13:00 local after the change.
        let w = parse_when("in 24 hours", n, &ny()).unwrap();
        assert_eq!(iso_local(w.due.ms, &ny()), "2027-03-14T13:00");
        // 2026-11-01: falls back, 01:30 happens twice.
        let n = ny()
            .to_ambiguous_timestamp(date(2026, 10, 31).at(12, 0, 0, 0))
            .compatible()
            .unwrap();
        let e = parse_when("tomorrow at 1:30am", n, &ny()).unwrap_err();
        assert!(e.contains("happens twice"), "{e}");
    }

    #[test]
    fn whole_day_due_ignores_time_zone() {
        let d = date_due(date(2026, 12, 18));
        let tokyo = TimeZone::get("Asia/Tokyo").unwrap();
        assert_eq!(due_date(d, &ny()), date(2026, 12, 18));
        assert_eq!(due_date(d, &tokyo), date(2026, 12, 18));
        assert_eq!(due_date(d, &TimeZone::UTC), date(2026, 12, 18));
    }

    #[test]
    fn formatting() {
        let today = date(2026, 12, 9);
        assert_eq!(fmt_date(date(2026, 12, 18), today), "Fri 18 Dec");
        assert_eq!(fmt_date(date(2027, 1, 4), today), "Mon 4 Jan 2027");
        assert_eq!(fmt_day(date(2026, 12, 10), today), "tomorrow");
        let w = parse_when("fri at 3pm", now(), &ny()).unwrap();
        assert_eq!(fmt_due(w.due, now(), &ny()), "Fri 11 Dec 15:00");
        assert_eq!(iso_due(date_due(today), &ny()), "2026-12-09");
    }

    #[test]
    fn overdue_rules() {
        let tz = ny();
        assert!(!is_overdue(date_due(date(2026, 12, 9)), now(), &tz));
        assert!(is_overdue(date_due(date(2026, 12, 8)), now(), &tz));
        let past = parse_when("today at 9am", now(), &tz).unwrap().due;
        assert!(is_overdue(past, now(), &tz));
    }
}
