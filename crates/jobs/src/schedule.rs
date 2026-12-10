//! Natural-language schedules, their structured form, and the next run.
//!
//! Grammar (case-insensitive, commas ignored):
//!
//! ```text
//! schedule := "every" days ["at"] times          every day at 5pm, every weekday at 8:30,
//!                                                 every mon and thu at 9am
//!           | ("daily" | "weekdays" | "weekends" | "on" days) ["at"] times
//!           | "every" [N] unit [clause]...        every 2 hours, every 30 minutes on
//!           | "hourly"                            weekdays between 9am and 5pm
//!           | "on the" D "of every month" ["at"] time
//!           | ("every month" | "monthly") ["on"] ["the"] D ["at"] time
//!           | ["once"] date ["at"] time           tomorrow at 9am, dec 12 at 3pm
//! days     := day ("and" day)*   day := day | weekday | weekend | monday... (plural too)
//! unit     := minute(s) | min(s) | hour(s) | hr(s) | "half hour"
//! clause   := "on" days | days | "between" time "and" time | "from" time "to" time
//! time     := H[:MM]am|pm | HH:MM | H:MM | "noon" | "midnight"
//! date     := what `littleguy_work::when` accepts as a whole day (today,
//!             tomorrow, fri, next mon, in 3 days, dec 12, 2026-12-12, ...)
//! ```
//!
//! Fixed meanings, not guesses:
//! - `H:MM` and `HH:MM` without am/pm are 24-hour (`8:30` is 08:30, `17:00`
//!   is 17:00). `1:00` to `6:59` without am/pm is refused: it is usually
//!   meant as the afternoon. A bare hour (`at 5`) is refused too.
//! - `midnight` is 00:00 (the start of the day the job runs on).
//! - "every 2 hours" counts from when the job is made (elapsed time, so it
//!   is not affected by daylight saving). An interval limited to days or a
//!   window counts from the window's start (or 00:00) each day.
//! - A window includes both ends: every 30 minutes between 9am and 5pm runs
//!   at 09:00, 09:30, ... 17:00.
//! - Monthly days are 1 to 28; later days do not exist in every month.
//! - A one-off needs a date and a time and must be in the future; a local
//!   time that does not exist or happens twice on a daylight-saving change
//!   is refused.
//!
//! Recurring local times on daylight-saving days: a time inside a gap (the
//! clocks go forward over it) runs at the same offset after the change
//! (02:30 becomes 03:30), and a time that happens twice runs once, the first
//! time. jiff's "compatible" disambiguation, as in RFC 5545.

use jiff::civil::{Date, Weekday};
use jiff::tz::{AmbiguousOffset, TimeZone};
use jiff::{Timestamp, ToSpan};
use littleguy_work::when::{due_date, fmt_day, local_date, parse_when};
use serde::{Deserialize, Serialize};
use std::fmt;

/// Shortest interval.
pub const MIN_INTERVAL_MINUTES: u32 = 5;
/// Longest interval (one day).
pub const MAX_INTERVAL_MINUTES: u32 = 24 * 60;

const HINT: &str = "Try every day at 5pm, every weekday at 8:30, every mon and thu at 9am, \
every 2 hours, every 30 minutes on weekdays between 9am and 5pm, on the 1st of every month \
at 9am, tomorrow at 9am or dec 12 at 3pm.";

/// A local time of day, minute precision. Serialised as `"HH:MM"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct TimeOfDay {
    hour: u8,
    minute: u8,
}

impl TimeOfDay {
    /// 00:00.
    pub const MIDNIGHT: TimeOfDay = TimeOfDay { hour: 0, minute: 0 };
    /// 12:00.
    pub const NOON: TimeOfDay = TimeOfDay {
        hour: 12,
        minute: 0,
    };
    /// 23:59.
    pub const LAST_MINUTE: TimeOfDay = TimeOfDay {
        hour: 23,
        minute: 59,
    };

    /// `None` unless `hour < 24` and `minute < 60`.
    pub fn new(hour: u8, minute: u8) -> Option<Self> {
        (hour < 24 && minute < 60).then_some(Self { hour, minute })
    }

    /// Hour, 0 to 23.
    pub fn hour(self) -> u8 {
        self.hour
    }

    /// Minute, 0 to 59.
    pub fn minute(self) -> u8 {
        self.minute
    }

    /// Minutes since 00:00.
    pub fn minutes(self) -> u32 {
        u32::from(self.hour) * 60 + u32::from(self.minute)
    }

    fn from_minutes(m: u32) -> Option<Self> {
        Self::new(u8::try_from(m / 60).ok()?, u8::try_from(m % 60).ok()?)
    }
}

impl fmt::Display for TimeOfDay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:02}:{:02}", self.hour, self.minute)
    }
}

impl From<TimeOfDay> for String {
    fn from(t: TimeOfDay) -> String {
        t.to_string()
    }
}

impl TryFrom<String> for TimeOfDay {
    type Error = String;
    fn try_from(s: String) -> Result<Self, String> {
        let bad = || format!("\"{s}\" is not a time like 08:30");
        let (h, m) = s.split_once(':').ok_or_else(bad)?;
        if h.len() != 2 || m.len() != 2 {
            return Err(bad());
        }
        let h: u8 = h.parse().map_err(|_| bad())?;
        let m: u8 = m.parse().map_err(|_| bad())?;
        TimeOfDay::new(h, m).ok_or_else(bad)
    }
}

/// A set of weekdays. Serialised as a list like `["mon", "thu"]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "Vec<String>", into = "Vec<String>")]
pub struct Days(u8);

const DAY_NAMES: [(&str, &str); 7] = [
    ("mon", "Mon"),
    ("tue", "Tue"),
    ("wed", "Wed"),
    ("thu", "Thu"),
    ("fri", "Fri"),
    ("sat", "Sat"),
    ("sun", "Sun"),
];

fn day_bit(w: Weekday) -> u8 {
    1 << u8::try_from(w.to_monday_zero_offset()).unwrap_or(0)
}

impl Days {
    /// Every day.
    pub const ALL: Days = Days(0x7f);
    /// Monday to Friday.
    pub const WEEKDAYS: Days = Days(0x1f);
    /// Saturday and Sunday.
    pub const WEEKENDS: Days = Days(0x60);
    /// No days.
    pub const NONE: Days = Days(0);

    /// Whether `w` is in the set.
    pub fn contains(self, w: Weekday) -> bool {
        self.0 & day_bit(w) != 0
    }

    /// The set plus `w`.
    pub fn with(self, w: Weekday) -> Days {
        Days(self.0 | day_bit(w))
    }

    /// Union.
    pub fn union(self, other: Days) -> Days {
        Days(self.0 | other.0)
    }

    /// No days at all.
    pub fn is_empty(self) -> bool {
        self.0 & 0x7f == 0
    }

    fn short_names(self) -> Vec<&'static str> {
        DAY_NAMES
            .iter()
            .enumerate()
            .filter(|(i, _)| self.0 & (1 << i) != 0)
            .map(|(_, (_, n))| *n)
            .collect()
    }

    /// "every day", "weekdays", "weekends", "Mon and Thu".
    fn phrase(self) -> String {
        match self {
            Days::ALL => "every day".into(),
            Days::WEEKDAYS => "weekdays".into(),
            Days::WEEKENDS => "weekends".into(),
            d => and_list(&d.short_names()),
        }
    }
}

impl From<Days> for Vec<String> {
    fn from(d: Days) -> Vec<String> {
        DAY_NAMES
            .iter()
            .enumerate()
            .filter(|(i, _)| d.0 & (1 << i) != 0)
            .map(|(_, (k, _))| (*k).to_owned())
            .collect()
    }
}

impl TryFrom<Vec<String>> for Days {
    type Error = String;
    fn try_from(v: Vec<String>) -> Result<Self, String> {
        let mut d = Days::NONE;
        for s in &v {
            let i = DAY_NAMES
                .iter()
                .position(|(k, _)| k == s)
                .ok_or_else(|| format!("\"{s}\" is not a day like mon"))?;
            d.0 |= 1 << i;
        }
        Ok(d)
    }
}

/// "a", "a and b", "a, b and c".
fn and_list<S: AsRef<str>>(items: &[S]) -> String {
    match items {
        [] => String::new(),
        [one] => one.as_ref().to_owned(),
        [rest @ .., last] => format!(
            "{} and {}",
            rest.iter()
                .map(AsRef::as_ref)
                .collect::<Vec<_>>()
                .join(", "),
            last.as_ref()
        ),
    }
}

/// When a job runs. Local times are in the job's time zone, which is
/// stored beside the schedule (see `Job::tz`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Schedule {
    /// Once, at an instant.
    Once {
        /// Unix ms.
        at_ms: i64,
    },
    /// On some weekdays at one or more local times.
    Weekly {
        /// Which days.
        days: Days,
        /// Local times, sorted, no duplicates.
        times: Vec<TimeOfDay>,
    },
    /// On a day of every month at a local time.
    Monthly {
        /// Day of the month, 1 to 28.
        day: u8,
        /// Local time.
        time: TimeOfDay,
    },
    /// Every N minutes of elapsed time, counted from an anchor.
    Every {
        /// Interval in minutes.
        minutes: u32,
        /// A slot; the others are whole intervals before and after it.
        anchor_ms: i64,
    },
    /// Every N minutes on some days within a local window: slots are
    /// `from`, `from + N`, ... up to and including `to`.
    EveryWithin {
        /// Interval in minutes.
        minutes: u32,
        /// Which days.
        days: Days,
        /// First slot of the day.
        from: TimeOfDay,
        /// Last possible slot of the day.
        to: TimeOfDay,
    },
}

impl Schedule {
    /// Read a stored schedule and check it.
    pub fn from_json(s: &str) -> Result<Schedule, String> {
        let sch: Schedule =
            serde_json::from_str(s).map_err(|e| format!("damaged schedule: {e}"))?;
        sch.validate()?;
        Ok(sch)
    }

    /// The stored form.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".into())
    }

    /// Check the invariants the parser guarantees.
    pub fn validate(&self) -> Result<(), String> {
        let interval = |m: u32| {
            if (MIN_INTERVAL_MINUTES..=MAX_INTERVAL_MINUTES).contains(&m) {
                Ok(())
            } else {
                Err(format!(
                    "the interval must be {MIN_INTERVAL_MINUTES} minutes to 24 hours"
                ))
            }
        };
        match self {
            Schedule::Once { .. } => Ok(()),
            Schedule::Weekly { days, times } => {
                if days.is_empty() || times.is_empty() || times.len() > 24 {
                    return Err("a weekly schedule needs days and 1 to 24 times".into());
                }
                if times.windows(2).any(|w| w[0] >= w[1]) {
                    return Err("times must be sorted and distinct".into());
                }
                Ok(())
            }
            Schedule::Monthly { day, .. } => {
                if (1..=28).contains(day) {
                    Ok(())
                } else {
                    Err("the day of the month must be 1 to 28".into())
                }
            }
            Schedule::Every { minutes, .. } => interval(*minutes),
            Schedule::EveryWithin {
                minutes,
                days,
                from,
                to,
            } => {
                interval(*minutes)?;
                if days.is_empty() {
                    return Err("an interval needs at least one day".into());
                }
                if from >= to {
                    return Err("the window must end after it starts".into());
                }
                Ok(())
            }
        }
    }

    /// Runs only once.
    pub fn is_one_off(&self) -> bool {
        matches!(self, Schedule::Once { .. })
    }

    /// The first slot strictly after `after`, or `None` when there is none
    /// (a one-off that has passed). Local times are read in `tz`.
    pub fn next_run(&self, after: Timestamp, tz: &TimeZone) -> Option<Timestamp> {
        match self {
            Schedule::Once { at_ms } => {
                let at = Timestamp::from_millisecond(*at_ms).ok()?;
                (at > after).then_some(at)
            }
            Schedule::Every { minutes, anchor_ms } => {
                let step = i64::from(*minutes).max(1) * 60_000;
                let t = after.as_millisecond();
                let next = if t < *anchor_ms {
                    // Earliest slot after `t` at or before the anchor.
                    anchor_ms - (anchor_ms - t - 1) / step * step
                } else {
                    anchor_ms + ((t - anchor_ms) / step + 1) * step
                };
                Timestamp::from_millisecond(next).ok()
            }
            Schedule::Weekly { days, times } => {
                let d0 = local_date(after, tz);
                let mut best: Option<Timestamp> = None;
                for off in -1..=8 {
                    let day = add_days(d0, off);
                    if !days.contains(day.weekday()) {
                        continue;
                    }
                    for t in times {
                        consider(&mut best, slot(day, *t, tz), after);
                    }
                }
                best
            }
            Schedule::Monthly { day, time } => {
                let first = local_date(after, tz).first_of_month();
                let mut best: Option<Timestamp> = None;
                for off in -1..=13_i32 {
                    let Ok(m) = first.checked_add(off.months()) else {
                        continue;
                    };
                    let Ok(d) = Date::new(m.year(), m.month(), i8::try_from(*day).unwrap_or(1))
                    else {
                        continue;
                    };
                    consider(&mut best, slot(d, *time, tz), after);
                    if best.is_some() && off > 0 {
                        break;
                    }
                }
                best
            }
            Schedule::EveryWithin {
                minutes,
                days,
                from,
                to,
            } => every_within_next(after, tz, *minutes, *days, *from, *to),
        }
    }

    /// A short description: "Weekdays at 08:30", "Every 2 hours".
    pub fn describe(&self, tz: &TimeZone) -> String {
        match self {
            Schedule::Once { at_ms } => {
                let ts = Timestamp::from_millisecond(*at_ms).unwrap_or(Timestamp::UNIX_EPOCH);
                format!("Once, {}", fmt_local(ts, tz))
            }
            Schedule::Weekly { days, times } => {
                let ts: Vec<String> = times.iter().map(ToString::to_string).collect();
                let at = and_list(&ts);
                match *days {
                    Days::ALL => format!("Every day at {at}"),
                    Days::WEEKDAYS => format!("Weekdays at {at}"),
                    Days::WEEKENDS => format!("Weekends at {at}"),
                    d => format!("Every {} at {at}", d.phrase()),
                }
            }
            Schedule::Monthly { day, time } => {
                format!("Monthly on the {} at {time}", ordinal(*day))
            }
            Schedule::Every { minutes, .. } => every_phrase(*minutes),
            Schedule::EveryWithin {
                minutes,
                days,
                from,
                to,
            } => {
                let mut s = every_phrase(*minutes);
                if *days != Days::ALL {
                    s.push_str(&format!(" on {}", days.phrase()));
                }
                if *from != TimeOfDay::MIDNIGHT || *to != TimeOfDay::LAST_MINUTE {
                    s.push_str(&format!(", {from}-{to}"));
                }
                s
            }
        }
    }
}

fn every_phrase(minutes: u32) -> String {
    match minutes {
        60 => "Every hour".into(),
        m if m % 60 == 0 => format!("Every {} hours", m / 60),
        m => format!("Every {m} min"),
    }
}

fn ordinal(n: u8) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// "Sat 12 Dec 2026 15:00" in `tz`.
pub fn fmt_local(ts: Timestamp, tz: &TimeZone) -> String {
    let dt = tz.to_datetime(ts);
    format!(
        "{} {} {} {} {:02}:{:02}",
        DAY_NAMES[usize::try_from(dt.weekday().to_monday_zero_offset()).unwrap_or(0)].1,
        dt.day(),
        MONTHS[usize::try_from(dt.month() - 1).unwrap_or(0)],
        dt.year(),
        dt.hour(),
        dt.minute()
    )
}

/// "today 15:00", "tomorrow 08:30", "Fri 18 Dec 08:30" relative to `now`.
pub fn fmt_next(ts: Timestamp, now: Timestamp, tz: &TimeZone) -> String {
    let dt = tz.to_datetime(ts);
    format!(
        "{} {:02}:{:02}",
        fmt_day(dt.date(), local_date(now, tz)),
        dt.hour(),
        dt.minute()
    )
}

fn add_days(d: Date, n: i64) -> Date {
    d.checked_add(n.days()).unwrap_or(d)
}

/// The instant of a local time on a date (compatible disambiguation).
fn slot(date: Date, t: TimeOfDay, tz: &TimeZone) -> Option<Timestamp> {
    let dt = date.at(
        i8::try_from(t.hour).ok()?,
        i8::try_from(t.minute).ok()?,
        0,
        0,
    );
    tz.to_ambiguous_timestamp(dt).compatible().ok()
}

fn consider(best: &mut Option<Timestamp>, cand: Option<Timestamp>, after: Timestamp) {
    if let Some(c) = cand {
        if c > after && best.is_none_or(|b| c < b) {
            *best = Some(c);
        }
    }
}

fn every_within_next(
    after: Timestamp,
    tz: &TimeZone,
    n: u32,
    days: Days,
    from: TimeOfDay,
    to: TimeOfDay,
) -> Option<Timestamp> {
    let n = n.max(1);
    let local = tz.to_datetime(after);
    let d0 = local.date();
    let count = (to.minutes() - from.minutes()) / n + 1;
    // Slots a daylight-saving shift (up to two hours) can reorder.
    let spread = 120 / n + 2;
    let after_min =
        u32::try_from(i32::from(local.hour()) * 60 + i32::from(local.minute())).unwrap_or(0);
    let mut best: Option<Timestamp> = None;
    let mut found_on: Option<i64> = None;
    for off in -1..=8_i64 {
        if found_on.is_some_and(|f| off > f + 1) {
            break;
        }
        let day = add_days(d0, off);
        if !days.contains(day.weekday()) {
            continue;
        }
        let k_start = match off {
            -1 => count.saturating_sub(spread),
            0 => (after_min.saturating_sub(from.minutes()) / n).saturating_sub(spread),
            _ => 0,
        };
        let mut first_hit: Option<u32> = None;
        for k in k_start..count {
            let Some(t) = TimeOfDay::from_minutes(from.minutes() + k * n) else {
                break;
            };
            if let Some(c) = slot(day, t, tz).filter(|c| *c > after) {
                first_hit.get_or_insert(k);
                consider(&mut best, Some(c), after);
            }
            if first_hit.is_some_and(|f| k >= f + spread) {
                break;
            }
        }
        if best.is_some() && found_on.is_none() {
            found_on = Some(off);
        }
    }
    best
}

// ---- parsing ----

fn weekday(word: &str) -> Option<Weekday> {
    let w = match word {
        "mon" | "monday" | "mondays" => Weekday::Monday,
        "tue" | "tues" | "tuesday" | "tuesdays" => Weekday::Tuesday,
        "wed" | "weds" | "wednesday" | "wednesdays" => Weekday::Wednesday,
        "thu" | "thur" | "thurs" | "thursday" | "thursdays" => Weekday::Thursday,
        "fri" | "friday" | "fridays" => Weekday::Friday,
        "sat" | "saturday" | "saturdays" => Weekday::Saturday,
        "sun" | "sunday" | "sundays" => Weekday::Sunday,
        _ => return None,
    };
    Some(w)
}

fn day_word(word: &str) -> Option<Days> {
    match word {
        "day" | "days" => Some(Days::ALL),
        "weekday" | "weekdays" => Some(Days::WEEKDAYS),
        "weekend" | "weekends" => Some(Days::WEEKENDS),
        w => weekday(w).map(|d| Days::NONE.with(d)),
    }
}

/// Days from the start of `words`: `day ("and" day)*`. Returns the set and
/// the words used.
fn parse_days(words: &[&str]) -> Option<(Days, usize)> {
    let mut days = day_word(words.first()?)?;
    let mut i = 1;
    loop {
        match (words.get(i), words.get(i + 1)) {
            (Some(&"and" | &"&"), Some(w)) if day_word(w).is_some() => {
                days = days.union(day_word(w).unwrap_or(Days::NONE));
                i += 2;
            }
            (Some(w), _) if day_word(w).is_some() => {
                days = days.union(day_word(w).unwrap_or(Days::NONE));
                i += 1;
            }
            _ => return Some((days, i)),
        }
    }
}

/// A time from the start of `words`: (time, words used), `None` if the first
/// word is not a time at all, `Err` if it is one but ambiguous or invalid.
fn parse_time(words: &[&str]) -> Result<Option<(TimeOfDay, usize)>, String> {
    let Some(&w) = words.first() else {
        return Ok(None);
    };
    match w {
        "noon" => return Ok(Some((TimeOfDay::NOON, 1))),
        "midnight" => return Ok(Some((TimeOfDay::MIDNIGHT, 1))),
        _ => {}
    }
    let (body, pm, used) = if let Some(b) = w.strip_suffix("am") {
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
    let h: u8 = h_str
        .parse()
        .map_err(|_| format!("Can't read \"{w}\" as a time."))?;
    let m: u8 = match m_str {
        Some(m) if m.len() == 2 && m.bytes().all(|b| b.is_ascii_digit()) => m
            .parse()
            .map_err(|_| format!("Can't read \"{w}\" as a time."))?,
        Some(_) => return Err(format!("Can't read \"{w}\" as a time. Try 3pm or 15:00.")),
        None => 0,
    };
    if m > 59 {
        return Err(format!("\"{w}\": minutes go up to 59."));
    }
    let t = match pm {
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
            TimeOfDay::new(h24, m)
        }
        None => {
            if m_str.is_none() {
                return Err(format!(
                    "Is \"{w}\" am or pm? Try {w}am, {w}pm or {:02}:00.",
                    h.min(23)
                ));
            }
            if h > 23 {
                return Err(format!("\"{w}\": hours go up to 23."));
            }
            if h_str.len() == 1 && (1..=6).contains(&h) {
                return Err(format!(
                    "Is \"{w}\" at night or in the afternoon? Try {w}am, {w}pm or {}:{m:02}.",
                    h + 12
                ));
            }
            TimeOfDay::new(h, m)
        }
    };
    Ok(t.map(|t| (t, used)))
}

/// `time ("and" time)*` filling all of `words`.
fn parse_times(words: &[&str], what: &str) -> Result<Vec<TimeOfDay>, String> {
    let words = match words.first() {
        Some(&"at") => &words[1..],
        _ => words,
    };
    if words.is_empty() {
        return Err(format!("At what time? Try {what} at 9am."));
    }
    let mut out = Vec::new();
    let mut i = 0;
    loop {
        let (t, used) = parse_time(&words[i..])?
            .ok_or_else(|| format!("I don't understand \"{}\" as a time.", words[i..].join(" ")))?;
        out.push(t);
        i += used;
        match words.get(i) {
            None => break,
            Some(&"and" | &"&") => i += 1,
            Some(&"at") => i += 1,
            Some(_) => {
                return Err(format!(
                    "I don't understand \"{}\". {HINT}",
                    words[i..].join(" ")
                ))
            }
        }
        if i >= words.len() {
            return Err("And what other time?".into());
        }
    }
    out.sort();
    out.dedup();
    if out.len() > 24 {
        return Err("That's too many times for one job (24 at most).".into());
    }
    Ok(out)
}

fn small_number(word: &str) -> Option<u32> {
    const WORDS: [&str; 12] = [
        "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven",
        "twelve",
    ];
    if let Some(i) = WORDS.iter().position(|w| *w == word) {
        return u32::try_from(i + 1).ok();
    }
    if word == "a" || word == "an" {
        return Some(1);
    }
    if word.is_empty() || word.len() > 4 || !word.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    word.parse().ok()
}

fn day_of_month(word: &str) -> Option<u8> {
    let digits = ["st", "nd", "rd", "th"]
        .iter()
        .find_map(|s| word.strip_suffix(s))
        .unwrap_or(word);
    if digits.is_empty() || digits.len() > 2 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok().filter(|d| (1..=31).contains(d))
}

fn check_month_day(d: u8) -> Result<u8, String> {
    if d > 28 {
        Err(format!(
            "Not every month has a {}, so I won't guess which day you mean. Pick a day from 1 to 28.",
            ordinal(d)
        ))
    } else {
        Ok(d)
    }
}

/// Parse a schedule phrase. `now` and `tz` resolve one-off dates and anchor
/// plain intervals. Never guesses: anything ambiguous or not understood is
/// an `Err` with a message for the user.
pub fn parse_schedule(text: &str, now: Timestamp, tz: &TimeZone) -> Result<Schedule, String> {
    let lower = text.trim().to_lowercase().replace(',', " ");
    let w: Vec<&str> = lower.split_whitespace().collect();
    let sch = match w.as_slice() {
        [] => Err(format!("When should it run? {HINT}")),
        ["every" | "each", "other", ..] => Err(
            "\"Every other\" isn't supported yet. Name the days instead, like every mon and thu at 9am."
                .into(),
        ),
        ["every" | "each", rest @ ..] => parse_every(rest, now),
        ["hourly", rest @ ..] => parse_interval_clauses(60, rest, now),
        ["daily", rest @ ..] => weekly(Days::ALL, rest, "daily"),
        ["monthly", rest @ ..] => parse_monthly_tail(rest),
        ["on", "the", d, rest @ ..] | ["the", d, rest @ ..] if day_of_month(d).is_some() => {
            parse_month_of(day_of_month(d).unwrap_or(1), rest)
        }
        ["on", rest @ ..] if is_recurring_days(rest) => {
            let (days, used) = parse_days(rest).unwrap_or((Days::NONE, 0));
            weekly(days, &rest[used..], "on weekdays")
        }
        _ if is_recurring_days(&w) => {
            let (days, used) = parse_days(&w).unwrap_or((Days::NONE, 0));
            weekly(days, &w[used..], "weekdays")
        }
        ["at", rest @ ..]
            if rest
                .iter()
                .any(|w| matches!(*w, "every" | "each" | "daily" | "weekdays" | "weekends")) =>
        {
            Err("Put the time last, like every day at 9am.".into())
        }
        ["once", rest @ ..] => parse_once(rest, now, tz),
        _ => parse_once(&w, now, tz),
    }?;
    sch.validate()?;
    Ok(sch)
}

/// Words that start with plural or group days ("weekdays", "mondays"): a
/// recurring schedule. A single weekday ("monday") is a one-off date.
fn is_recurring_days(words: &[&str]) -> bool {
    match words.first() {
        Some(w) => {
            matches!(*w, "weekdays" | "weekends")
                || (w.ends_with("days") && *w != "days" && weekday(w).is_some())
        }
        None => false,
    }
}

fn weekly(days: Days, rest: &[&str], what: &str) -> Result<Schedule, String> {
    let times = parse_times(rest, what)?;
    Ok(Schedule::Weekly { days, times })
}

fn parse_every(r: &[&str], now: Timestamp) -> Result<Schedule, String> {
    match r {
        [] => Err(format!("Every what? {HINT}")),
        ["month", rest @ ..] => parse_monthly_tail(rest),
        ["week", ..] => Err("Which day of the week? Try every mon at 9am.".into()),
        ["year", ..] | ["years", ..] => Err("Yearly jobs aren't supported yet.".into()),
        ["half", "hour", rest @ ..] | ["half", "an", "hour", rest @ ..] => {
            parse_interval_clauses(30, rest, now)
        }
        [unit, rest @ ..] if interval_unit(unit).is_some() => {
            parse_interval_clauses(interval_unit(unit).unwrap_or(60), rest, now)
        }
        [n, unit, rest @ ..] if small_number(n).is_some() && interval_unit(unit).is_some() => {
            let n = small_number(n).unwrap_or(1);
            let minutes = n.saturating_mul(interval_unit(unit).unwrap_or(1));
            parse_interval_clauses(minutes, rest, now)
        }
        [n, unit, ..]
            if small_number(n).is_some()
                && matches!(*unit, "day" | "days" | "week" | "weeks" | "month" | "months") =>
        {
            Err("I can repeat every few minutes or hours. For days, name them: every day at 9am, or every mon and thu at 9am.".to_string())
        }
        [n, ..] if small_number(n).is_some() => Err(format!(
            "Every {n} what? Try every {n} minutes or every {n} hours."
        )),
        [n, ..] if n.contains('.') => {
            Err("Use whole minutes, like every 90 minutes.".to_string())
        }
        _ => match parse_days(r) {
            Some((days, used)) => {
                if r.get(used) == Some(&"between") || r.get(used) == Some(&"from") {
                    return Err("How often in that window? Try every 30 minutes on weekdays between 9am and 5pm.".into());
                }
                let what = format!("every {}", r[..used].join(" "));
                weekly(days, &r[used..], &what)
            }
            None => Err(format!("I don't understand \"every {}\". {HINT}", r.join(" "))),
        },
    }
}

/// Minutes per unit.
fn interval_unit(word: &str) -> Option<u32> {
    match word {
        "minute" | "minutes" | "min" | "mins" => Some(1),
        "hour" | "hours" | "hr" | "hrs" => Some(60),
        _ => None,
    }
}

fn parse_interval_clauses(minutes: u32, rest: &[&str], now: Timestamp) -> Result<Schedule, String> {
    if minutes < MIN_INTERVAL_MINUTES {
        return Err(format!(
            "That's too often. The shortest interval is {MIN_INTERVAL_MINUTES} minutes."
        ));
    }
    if minutes > MAX_INTERVAL_MINUTES {
        return Err(
            "The longest interval is 24 hours. For longer, name the days: every mon at 9am.".into(),
        );
    }
    let mut days: Option<Days> = None;
    let mut window: Option<(TimeOfDay, TimeOfDay)> = None;
    let mut i = 0;
    while i < rest.len() {
        let w = rest[i];
        if w == "at" {
            return Err("An interval runs all day. To limit it, say between 9am and 5pm.".into());
        }
        if w == "between" || w == "from" {
            if window.is_some() {
                return Err("Give one window, like between 9am and 5pm.".into());
            }
            let joiners: &[&str] = if w == "between" {
                &["and", "&"]
            } else {
                &["to", "until", "till", "-"]
            };
            let (start, used) = parse_time(&rest[i + 1..])?
                .ok_or_else(|| format!("From what time? Try {w} 9am and 5pm."))?;
            i += 1 + used;
            if !rest.get(i).is_some_and(|j| joiners.contains(j)) {
                return Err(format!(
                    "Until when? Try {}.",
                    if w == "between" {
                        "between 9am and 5pm"
                    } else {
                        "from 9am to 5pm"
                    }
                ));
            }
            let (end, used) = parse_time(&rest[i + 1..])?
                .ok_or_else(|| "Until what time? Try 5pm or 17:00.".to_string())?;
            i += 1 + used;
            if end <= start {
                return Err("The window has to end after it starts, on the same day.".into());
            }
            window = Some((start, end));
            continue;
        }
        let day_words = if w == "on" {
            &rest[i + 1..]
        } else {
            &rest[i..]
        };
        if let Some((d, used)) = parse_days(day_words) {
            if days.is_some() {
                return Err("Name the days once, like on weekdays.".into());
            }
            days = Some(d);
            i += used + usize::from(w == "on");
            continue;
        }
        return Err(format!(
            "I don't understand \"{}\". {HINT}",
            rest[i..].join(" ")
        ));
    }
    match (days, window) {
        (None, None) => {
            // Elapsed time from now, on the minute.
            let anchor = now.as_millisecond().div_euclid(60_000) * 60_000;
            Ok(Schedule::Every {
                minutes,
                anchor_ms: anchor,
            })
        }
        (d, w) => {
            let (from, to) = w.unwrap_or((TimeOfDay::MIDNIGHT, TimeOfDay::LAST_MINUTE));
            Ok(Schedule::EveryWithin {
                minutes,
                days: d.unwrap_or(Days::ALL),
                from,
                to,
            })
        }
    }
}

/// After "every month" / "monthly": `["on"] ["the"] D ["at"] time`.
fn parse_monthly_tail(rest: &[&str]) -> Result<Schedule, String> {
    let mut r = rest;
    if r.first() == Some(&"on") {
        r = &r[1..];
    }
    if r.first() == Some(&"the") {
        r = &r[1..];
    }
    if r.first() == Some(&"last") {
        return Err(
            "The last day of the month isn't supported yet. Pick a day from 1 to 28.".into(),
        );
    }
    let d = r
        .first()
        .and_then(|w| day_of_month(w))
        .ok_or_else(|| "Which day of the month? Try every month on the 1st at 9am.".to_string())?;
    month_day_at(d, &r[1..])
}

/// After "on the D": `"of" ("every" | "each") "month" ["at"] time`.
fn parse_month_of(d: u8, rest: &[&str]) -> Result<Schedule, String> {
    match rest {
        ["of", "every" | "each" | "the", "month", tail @ ..] => month_day_at(d, tail),
        _ => Err(format!(
            "Of every month? Try on the {} of every month at 9am.",
            ordinal(d)
        )),
    }
}

fn month_day_at(d: u8, rest: &[&str]) -> Result<Schedule, String> {
    let day = check_month_day(d)?;
    let times = parse_times(rest, &format!("on the {} of every month", ordinal(day)))?;
    match times.as_slice() {
        [time] => Ok(Schedule::Monthly { day, time: *time }),
        _ => Err("A monthly job runs at one time of day.".into()),
    }
}

fn local_exact(date: Date, t: TimeOfDay, tz: &TimeZone) -> Result<Timestamp, String> {
    let dt = date.at(
        i8::try_from(t.hour).unwrap_or(0),
        i8::try_from(t.minute).unwrap_or(0),
        0,
        0,
    );
    let amb = tz.to_ambiguous_timestamp(dt);
    match amb.offset() {
        AmbiguousOffset::Unambiguous { .. } => amb.compatible().map_err(|e| e.to_string()),
        AmbiguousOffset::Gap { .. } => Err(format!(
            "{t} doesn't exist on {date}: the clocks go forward then. Pick another time."
        )),
        AmbiguousOffset::Fold { .. } => Err(format!(
            "{t} happens twice on {date}: the clocks go back then. Pick another time."
        )),
    }
}

/// A one-off: a date (as for due dates) and a time.
fn parse_once(words: &[&str], now: Timestamp, tz: &TimeZone) -> Result<Schedule, String> {
    if words.is_empty() {
        return Err(format!("When? {HINT}"));
    }
    let phrase = words.join(" ");
    // Split off the time: after the last "at", or a time at the end.
    let split = if let Some(pos) = words.iter().rposition(|w| *w == "at") {
        let tw = &words[pos + 1..];
        let (t, used) = parse_time(tw)?.ok_or_else(|| {
            if tw.is_empty() {
                "At what time? Try tomorrow at 9am.".to_string()
            } else {
                format!("I don't understand \"{}\" as a time.", tw.join(" "))
            }
        })?;
        if used != tw.len() {
            return Err(format!("I don't understand \"{phrase}\". {HINT}"));
        }
        Some((&words[..pos], t))
    } else {
        let mut found = None;
        for n in [2, 1] {
            if words.len() >= n {
                if let Ok(Some((t, used))) = parse_time(&words[words.len() - n..]) {
                    if used == n {
                        found = Some((&words[..words.len() - n], t));
                        break;
                    }
                }
            }
        }
        found
    };
    let at = match split {
        Some((date_words, t)) => {
            let date = if date_words.is_empty() {
                local_date(now, tz)
            } else {
                let w = parse_when(&date_words.join(" "), now, tz)?;
                if !w.due.is_date {
                    return Err(format!(
                        "Give a day and then a time, like tomorrow at 9am. {HINT}"
                    ));
                }
                due_date(w.due, tz)
            };
            local_exact(date, t, tz)?
        }
        None => {
            let w = parse_when(&phrase, now, tz).map_err(|e| {
                if e.contains("don't understand") {
                    format!("I don't understand \"{phrase}\". {HINT}")
                } else {
                    e
                }
            })?;
            if w.due.is_date {
                return Err(format!("At what time? Try {phrase} at 9am."));
            }
            Timestamp::from_millisecond(w.due.ms).map_err(|e| e.to_string())?
        }
    };
    if at <= now {
        return Err("That time has already passed.".into());
    }
    Ok(Schedule::Once {
        at_ms: at.as_millisecond(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_words() {
        let t = |s: &str| {
            let w: Vec<&str> = s.split_whitespace().collect();
            parse_time(&w).map(|o| o.map(|(t, n)| (t.to_string(), n)))
        };
        assert_eq!(t("5pm"), Ok(Some(("17:00".into(), 1))));
        assert_eq!(t("5 pm"), Ok(Some(("17:00".into(), 2))));
        assert_eq!(t("12am"), Ok(Some(("00:00".into(), 1))));
        assert_eq!(t("8:30"), Ok(Some(("08:30".into(), 1))));
        assert_eq!(t("17:00"), Ok(Some(("17:00".into(), 1))));
        assert_eq!(t("08:05"), Ok(Some(("08:05".into(), 1))));
        assert_eq!(t("noon"), Ok(Some(("12:00".into(), 1))));
        assert_eq!(t("midnight"), Ok(Some(("00:00".into(), 1))));
        assert!(t("5").unwrap_err().contains("am or pm"));
        assert!(t("2:30").unwrap_err().contains("afternoon"));
        assert!(t("13pm").unwrap_err().contains("1 to 12"));
        assert!(t("24:00").unwrap_err().contains("up to 23"));
        assert_eq!(t("tomorrow"), Ok(None));
    }

    #[test]
    fn serde_shapes() {
        let s = Schedule::Weekly {
            days: Days::WEEKDAYS,
            times: vec![TimeOfDay::new(8, 30).unwrap()],
        };
        let j = s.to_json();
        assert_eq!(
            j,
            r#"{"type":"weekly","days":["mon","tue","wed","thu","fri"],"times":["08:30"]}"#
        );
        assert_eq!(Schedule::from_json(&j).unwrap(), s);
        assert!(Schedule::from_json(r#"{"type":"weekly","days":[],"times":["08:30"]}"#).is_err());
        assert!(
            Schedule::from_json(r#"{"type":"weekly","days":["mon"],"times":["8:30"]}"#).is_err()
        );
        assert!(Schedule::from_json(r#"{"type":"monthly","day":31,"time":"08:30"}"#).is_err());
        assert!(Schedule::from_json(r#"{"type":"every","minutes":1,"anchor_ms":0}"#).is_err());
        assert!(Schedule::from_json(r#"{"type":"nope"}"#).is_err());
    }

    #[test]
    fn ordinals_and_lists() {
        assert_eq!(ordinal(1), "1st");
        assert_eq!(ordinal(2), "2nd");
        assert_eq!(ordinal(3), "3rd");
        assert_eq!(ordinal(11), "11th");
        assert_eq!(ordinal(22), "22nd");
        assert_eq!(and_list(&["a", "b", "c"]), "a, b and c");
    }
}
