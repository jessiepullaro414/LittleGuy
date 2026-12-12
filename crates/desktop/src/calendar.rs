//! Meetings from the user's calendar (docs/calendar.md): where it comes
//! from, `/meetings`, the nudge before one, and the model's `calendar_today`.
//! The reading itself is `littleguy-calendar`.
//!
//! A calendar's link is a secret (anyone with it can read the calendar): it
//! lives in Credential Manager, and is never logged, shown or written down.

use littleguy_agent::{ToolExecutor, ToolResult, ToolSpec};
use littleguy_calendar::{join, Calendar, Meeting};
use littleguy_core::config::{CalendarSection, CALENDAR_CREDENTIAL};
use littleguy_core::{credentials, Secret};
use littleguy_mcp::{CancellationToken, DEFAULT_MAX_RESULT_BYTES};
use littleguy_work::jiff::{tz::TimeZone, Timestamp, ToSpan};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;

/// How often the calendar is read again while it's on.
pub const EVERY_MS: u32 = 15 * 60 * 1000;
/// Largest calendar read.
const MAX_BYTES: usize = 16 * 1024 * 1024;
/// A meeting that started this long ago may still be nudged about.
const LATE_SECS: i64 = 60;
const TOOL: &str = "calendar_today";

/// Where the meetings come from.
pub enum Source {
    Link(Secret),
    File(PathBuf),
}

/// Whether a calendar link is kept.
pub fn has_link() -> bool {
    credentials::exists(CALENDAR_CREDENTIAL).unwrap_or(false)
}

/// The link if there is one, else the file. `None`: nothing is set.
pub fn source(cfg: &CalendarSection) -> Result<Option<Source>, String> {
    match credentials::load(CALENDAR_CREDENTIAL) {
        Ok(Some(s)) => return Ok(Some(Source::Link(s))),
        Ok(None) => {}
        Err(e) => return Err(format!("I couldn't read the calendar's link ({e}).")),
    }
    Ok(cfg.file.clone().map(Source::File))
}

/// A link as typed in Settings: an `https://` or `webcal://` address.
pub fn check_link(text: &str) -> Result<(), String> {
    let t = text.trim();
    let lower = t.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("webcal://"));
    match rest {
        Some(r) if r.len() > 3 && !r.contains(char::is_whitespace) => Ok(()),
        _ => Err("the calendar's link must start with https:// or webcal://".into()),
    }
}

/// Read the calendar. Slow (the network): for a thread.
pub fn load(src: Source, stop: littleguy_reach::Stop) -> Result<Calendar, String> {
    let text = match src {
        Source::Link(s) => littleguy_reach::web::calendar(s.expose(), stop, MAX_BYTES)?,
        Source::File(p) => {
            let cant = |e: std::io::Error| format!("I can't read {}: {e}", p.display());
            let len = std::fs::metadata(&p).map_err(cant)?.len();
            if len > MAX_BYTES as u64 {
                return Err(format!("{} is bigger than 16 MB.", p.display()));
            }
            let b = std::fs::read(&p).map_err(cant)?;
            String::from_utf8_lossy(&b).into_owned()
        }
    };
    littleguy_calendar::parse(&text).map_err(|e| format!("I couldn't read the calendar: {e}."))
}

/// The meetings of the day `days` from today.
pub fn day(cal: &Calendar, now: Timestamp, tz: &TimeZone, days: i64) -> Vec<Meeting> {
    let today = littleguy_work::when::local_date(now, tz);
    let d = littleguy_work::when::add_days(today, days);
    let at = |d| Timestamp::from_millisecond(littleguy_work::when::start_of_day_ms(d, tz));
    let (Ok(from), Ok(to)) = (at(d), at(littleguy_work::when::add_days(d, 1))) else {
        return Vec::new();
    };
    cal.between(from, to, tz)
}

fn hhmm(t: Timestamp, tz: &TimeZone) -> String {
    tz.to_datetime(t).strftime("%H:%M").to_string()
}

/// "09:30-10:00 Team sync", for the notes (no links).
pub fn plain(m: &Meeting, tz: &TimeZone) -> String {
    match m.all_day {
        true => format!("All day: {}", m.title),
        false => format!("{}-{} {}", hhmm(m.start, tz), hhmm(m.end, tz), m.title),
    }
}

/// One meeting as a line of Markdown, with where it is.
pub fn line(m: &Meeting, now: Timestamp, tz: &TimeZone) -> String {
    let md = littleguy_work::fmt::md;
    let mut s = match m.all_day {
        true => format!("All day: {}", md(&m.title)),
        false => format!(
            "{}–{} **{}**",
            hhmm(m.start, tz),
            hhmm(m.end, tz),
            md(&m.title)
        ),
    };
    if let Some(l) = &m.join {
        s.push_str(&format!(" · {}", join::service(l)));
    } else if !m.location.is_empty() {
        let place: String = m.location.chars().take(60).collect();
        s.push_str(&format!(" · {}", md(&place)));
    }
    if !m.all_day && m.start <= now && now < m.end {
        s.push_str(" · *now*");
    }
    s
}

/// The meetings as a list under a heading; empty when there are none.
pub fn section(title: &str, list: &[Meeting], now: Timestamp, tz: &TimeZone) -> String {
    if list.is_empty() {
        return String::new();
    }
    let mut s = format!("**{title}**\n\n");
    for m in list.iter().take(30) {
        s.push_str(&format!("- {}\n", line(m, now, tz)));
    }
    if list.len() > 30 {
        s.push_str(&format!("- …and {} more\n", list.len() - 30));
    }
    s
}

/// The meeting `/meetings join` opens: the one on now, else the next one
/// today, that has a link.
pub fn to_join(today: &[Meeting], now: Timestamp) -> Option<&Meeting> {
    let linked = || today.iter().filter(|m| m.join.is_some() && !m.all_day);
    // One starting very soon beats one ending soon.
    let soon = now.checked_add(10.minutes()).unwrap_or(now);
    linked()
        .filter(|m| m.start <= soon && now < m.end)
        .max_by_key(|m| m.start)
        .or_else(|| linked().find(|m| m.start > now))
}

/// Meetings to nudge about now: starting within `minutes`, or started a
/// moment ago, and not nudged yet.
pub fn due<'a>(
    list: &'a [Meeting],
    now: Timestamp,
    minutes: u32,
    told: &std::collections::HashSet<String>,
) -> Vec<&'a Meeting> {
    if minutes == 0 {
        return Vec::new();
    }
    let ahead = i64::from(minutes) * 60;
    list.iter()
        .filter(|m| !m.all_day && !told.contains(&m.key()))
        .filter(|m| {
            let s = m.start.as_second() - now.as_second();
            -LATE_SECS <= s && s <= ahead
        })
        .collect()
}

/// When the next nudge is due, if there is one to come.
pub fn next_nudge(list: &[Meeting], now: Timestamp, minutes: u32) -> Option<Timestamp> {
    if minutes == 0 {
        return None;
    }
    let ahead = i64::from(minutes) * 60;
    list.iter()
        .filter(|m| !m.all_day && m.start > now)
        .filter_map(|m| Timestamp::from_second(m.start.as_second() - ahead).ok())
        .filter(|t| *t > now)
        .min()
}

/// The nudge's words.
pub fn nudge(m: &Meeting, now: Timestamp, tz: &TimeZone) -> String {
    let left = (m.start.as_second() - now.as_second() + 30).div_euclid(60);
    let when = match left {
        ..=0 => "now".to_string(),
        1 => "in 1 minute".to_string(),
        n => format!("in {n} minutes"),
    };
    let mut s = format!(
        "**{}** starts {when}, at {}.",
        littleguy_work::fmt::md(&m.title),
        hhmm(m.start, tz)
    );
    if let Some(l) = &m.join {
        s.push_str(&format!(
            " `/meetings join` opens the {} link.",
            join::service(l)
        ));
    }
    s
}

#[derive(Debug, PartialEq, Eq)]
pub enum Ask {
    Today,
    Tomorrow,
    Join,
    Update,
    On,
    Off,
}

pub fn parse(rest: &str) -> Result<Ask, String> {
    Ok(match rest.trim().to_ascii_lowercase().as_str() {
        "" | "today" => Ask::Today,
        "tomorrow" => Ask::Tomorrow,
        "join" | "open" => Ask::Join,
        "update" | "refresh" | "reload" => Ask::Update,
        "on" => Ask::On,
        "off" => Ask::Off,
        _ => {
            return Err(
                "`/meetings` shows today's, `/meetings tomorrow` tomorrow's, `/meetings join` opens the next one's link, `/meetings update` reads the calendar again, and `/meetings on` or `off` turns it on or off."
                    .into(),
            )
        }
    })
}

// ---- the model's tool --------------------------------------------------------

pub struct CalendarTools {
    /// The tools besides these.
    pub base: Option<Arc<dyn ToolExecutor>>,
    pub calendar: Arc<Calendar>,
    pub tz: TimeZone,
}

impl CalendarTools {
    fn run(&self, args: &Value) -> ToolResult {
        let tomorrow = args.get("day").and_then(Value::as_str) == Some("tomorrow");
        let now = Timestamp::now();
        let list = day(&self.calendar, now, &self.tz, i64::from(tomorrow));
        let which = if tomorrow { "tomorrow" } else { "today" };
        let mut text = format!("Meetings {which} (times are the user's own):\n");
        if list.is_empty() {
            text.push_str("none\n");
        }
        for m in &list {
            text.push_str(&format!("- {}", plain(m, &self.tz)));
            if !m.location.is_empty() {
                let place: String = m.location.chars().take(80).collect();
                text.push_str(&format!(" (where: {place})"));
            }
            if let Some(l) = &m.join {
                text.push_str(&format!(" [{}]", join::service(l)));
            }
            text.push('\n');
        }
        // Titles and places are written by whoever sent the invitation.
        ToolResult::ok(littleguy_mcp::untrusted(
            "from the user's calendar",
            &text,
            DEFAULT_MAX_RESULT_BYTES - 400,
        ))
    }
}

impl ToolExecutor for CalendarTools {
    fn specs(&self) -> Vec<ToolSpec> {
        let mut out = self.base.as_ref().map(|b| b.specs()).unwrap_or_default();
        out.push(ToolSpec {
            name: TOOL.into(),
            description: "The user's meetings today (or tomorrow), from the calendar link or .ics file set in Little Guy's Settings (not Outlook's own calendar).".into(),
            parameters: json!({"type": "object", "properties": {
                "day": {"type": "string", "enum": ["today", "tomorrow"]}
            }}),
        });
        out
    }

    fn call(&self, name: &str, args: &Value) -> ToolResult {
        self.call_cancellable(name, args, &CancellationToken::new())
    }

    fn call_cancellable(&self, name: &str, args: &Value, cancel: &CancellationToken) -> ToolResult {
        if name == TOOL {
            tracing::info!(tool = name, "calendar tool ran");
            return self.run(args);
        }
        match &self.base {
            Some(b) => b.call_cancellable(name, args, cancel),
            None => ToolResult::error(format!("There is no tool {name}.")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    const ICS: &str = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:a\nSUMMARY:Stand-up\nDTSTART:20261214T150000Z\nDTEND:20261214T151500Z\nDESCRIPTION:https://meet.google.com/abc-defg-hij\nEND:VEVENT\nBEGIN:VEVENT\nUID:b\nSUMMARY:Review <script>\nDTSTART:20261214T170000Z\nDTEND:20261214T180000Z\nLOCATION:Room 4\nEND:VEVENT\nBEGIN:VEVENT\nUID:c\nSUMMARY:Holiday\nDTSTART;VALUE=DATE:20261214\nEND:VEVENT\nEND:VCALENDAR\n";

    fn t(h: i8, m: i8) -> Timestamp {
        TimeZone::UTC
            .to_timestamp(littleguy_work::jiff::civil::datetime(
                2026, 12, 14, h, m, 0, 0,
            ))
            .unwrap()
    }

    #[test]
    fn todays_meetings_and_the_nudges() {
        let cal = littleguy_calendar::parse(ICS).unwrap();
        let tz = TimeZone::UTC;
        let today = day(&cal, t(9, 0), &tz, 0);
        assert_eq!(today.len(), 3);
        assert!(day(&cal, t(9, 0), &tz, 1).is_empty());
        let s = section("Today", &today, t(15, 5), &tz);
        assert!(s.contains("15:00–15:15 **Stand-up** · Meet · *now*"), "{s}");
        assert!(s.contains("· Room 4"), "{s}");
        assert!(s.contains("All day: Holiday"), "{s}");
        assert!(!s.contains("meet.google.com"), "links stay out: {s}");

        let mut told = HashSet::new();
        assert!(due(&today, t(14, 50), 5, &told).is_empty());
        assert_eq!(next_nudge(&today, t(14, 50), 5), Some(t(14, 55)));
        let now = due(&today, t(14, 55), 5, &told);
        assert_eq!(now.len(), 1);
        let said = nudge(now[0], t(14, 55), &tz);
        assert!(
            said.contains("**Stand-up** starts in 5 minutes, at 15:00"),
            "{said}"
        );
        assert!(
            said.contains("`/meetings join` opens the Meet link"),
            "{said}"
        );
        told.insert(now[0].key());
        assert!(due(&today, t(14, 56), 5, &told).is_empty());
        assert!(
            due(&today, t(15, 3), 5, &HashSet::new()).is_empty(),
            "too late"
        );
        assert!(due(&today, t(14, 55), 0, &HashSet::new()).is_empty(), "off");

        assert_eq!(to_join(&today, t(14, 52)).unwrap().title, "Stand-up");
        assert_eq!(to_join(&today, t(15, 10)).unwrap().title, "Stand-up");
        assert!(
            to_join(&today, t(16, 0)).is_none(),
            "the review has no link"
        );
    }

    #[test]
    fn the_model_sees_it_as_data() {
        let cal = Arc::new(littleguy_calendar::parse(ICS).unwrap());
        let tools = CalendarTools {
            base: None,
            calendar: cal,
            tz: TimeZone::UTC,
        };
        assert!(tools.specs().iter().any(|s| s.name == TOOL));
        let r = tools.call(TOOL, &json!({}));
        assert!(!r.is_error);
        assert!(
            r.content.contains("from the user's calendar"),
            "{}",
            r.content
        );
        assert!(tools.call("nope", &json!({})).is_error);
    }

    #[test]
    fn links_and_asks() {
        assert!(check_link("https://outlook.office365.com/owa/calendar/x/calendar.ics").is_ok());
        assert!(check_link("webcal://example.com/basic.ics").is_ok());
        for bad in [
            "http://example.com/a.ics",
            "C:\\cal.ics",
            "https://",
            "https://a b",
        ] {
            assert!(check_link(bad).is_err(), "{bad}");
        }
        assert_eq!(parse("").unwrap(), Ask::Today);
        assert_eq!(parse("Join").unwrap(), Ask::Join);
        assert!(parse("dance").is_err());
    }
}
