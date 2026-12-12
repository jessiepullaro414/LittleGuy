//! Reading an iCalendar file (RFC 5545): its events, nothing else.

use crate::rrule::{Freq, Rule};
use jiff::civil::{Date, DateTime, Weekday};
use jiff::tz::TimeZone;
use jiff::Timestamp;

/// Most events read from one calendar.
pub const MAX_EVENTS: usize = 50_000;

/// A date or time as the file gives it.
#[derive(Debug, Clone)]
pub(crate) enum When {
    /// A whole day.
    Date(Date),
    /// No zone given: the user's own.
    Local(DateTime),
    /// UTC.
    At(Timestamp),
    Zoned(DateTime, TimeZone),
}

impl When {
    pub fn is_date(&self) -> bool {
        matches!(self, When::Date(_))
    }

    /// The civil time and the zone it is in.
    pub fn civil(&self, local: &TimeZone) -> (DateTime, TimeZone) {
        match self {
            When::Date(d) => (d.to_datetime(jiff::civil::Time::midnight()), local.clone()),
            When::Local(dt) => (*dt, local.clone()),
            When::At(t) => (TimeZone::UTC.to_datetime(*t), TimeZone::UTC),
            When::Zoned(dt, z) => (*dt, z.clone()),
        }
    }

    pub fn ts(&self, local: &TimeZone) -> Timestamp {
        let (dt, z) = self.civil(local);
        z.to_timestamp(dt).unwrap_or_default()
    }
}

/// One VEVENT.
#[derive(Debug, Clone)]
pub(crate) struct Raw {
    pub uid: String,
    pub title: String,
    pub location: String,
    pub description: String,
    /// URL and the services' own properties for the join link.
    pub links: Vec<String>,
    pub start: When,
    pub end: Option<When>,
    /// DURATION, in seconds.
    pub duration: Option<i64>,
    pub rule: Option<Rule>,
    pub exdates: Vec<When>,
    pub recurrence_id: Option<When>,
    pub cancelled: bool,
}

/// What can't be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    NotACalendar,
    TooMany,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            ParseError::NotACalendar => "that isn't a calendar (no BEGIN:VCALENDAR)",
            ParseError::TooMany => "that calendar has too many events",
        })
    }
}

/// A property: its name (upper case), parameters and value.
struct Prop {
    name: String,
    params: Vec<(String, String)>,
    value: String,
}

impl Prop {
    fn param(&self, key: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
}

/// Lines joined back where they were folded.
fn unfold(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for l in text.split('\n') {
        let l = l.strip_suffix('\r').unwrap_or(l);
        match (l.strip_prefix([' ', '\t']), out.last_mut()) {
            (Some(rest), Some(last)) => last.push_str(rest),
            _ => out.push(l.to_string()),
        }
    }
    out
}

fn prop(line: &str) -> Option<Prop> {
    // The value starts at the first colon that isn't in quotes.
    let mut quoted = false;
    let colon = line.char_indices().find_map(|(i, c)| {
        match c {
            '"' => quoted = !quoted,
            ':' if !quoted => return Some(i),
            _ => {}
        }
        None
    })?;
    let (head, value) = (&line[..colon], &line[colon + 1..]);
    let mut parts = split_unquoted(head, ';').into_iter();
    let name = parts.next()?.trim().to_ascii_uppercase();
    let params = parts
        .filter_map(|p| {
            let (k, v) = p.split_once('=')?;
            Some((
                k.trim().to_ascii_uppercase(),
                v.trim().trim_matches('"').to_string(),
            ))
        })
        .collect();
    Some(Prop {
        name,
        params,
        value: value.to_string(),
    })
}

fn split_unquoted(s: &str, sep: char) -> Vec<&str> {
    let (mut out, mut quoted, mut from) = (Vec::new(), false, 0);
    for (i, c) in s.char_indices() {
        if c == '"' {
            quoted = !quoted;
        } else if c == sep && !quoted {
            out.push(&s[from..i]);
            from = i + c.len_utf8();
        }
    }
    out.push(&s[from..]);
    out
}

/// TEXT values: `\n`, `\,`, `\;` and `\\`.
fn text(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut it = v.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n' | 'N') => out.push('\n'),
            Some(o) => out.push(o),
            None => {}
        }
    }
    out
}

fn num<T: std::str::FromStr>(s: &str) -> Option<T> {
    s.trim().parse().ok()
}

fn date_of(s: &str) -> Option<Date> {
    let s = s.get(..8)?;
    Date::new(num(&s[..4])?, num(&s[4..6])?, num(&s[6..8])?).ok()
}

/// A DATE or DATE-TIME value. `tzid` is looked up with `zones`.
pub(crate) fn when(value: &str, tzid: Option<&str>, zones: &[(String, i32)]) -> Option<When> {
    let v = value.trim();
    let d = date_of(v)?;
    let Some(t) = v.get(8..).filter(|t| !t.is_empty()) else {
        return Some(When::Date(d));
    };
    let t = t.strip_prefix('T')?;
    let (t, utc) = match t.strip_suffix(['Z', 'z']) {
        Some(t) => (t, true),
        None => (t, false),
    };
    let h: i8 = num(t.get(..2)?)?;
    let m: i8 = num(t.get(2..4)?)?;
    let s: i8 = num(t.get(4..6)?)?;
    let dt = DateTime::new(d.year(), d.month(), d.day(), h, m, s.min(59), 0).ok()?;
    if utc {
        return TimeZone::UTC.to_timestamp(dt).ok().map(When::At);
    }
    Some(match tzid.and_then(|z| crate::zones::zone(z, zones)) {
        Some(z) => When::Zoned(dt, z),
        None => When::Local(dt),
    })
}

fn when_of(p: &Prop, zones: &[(String, i32)]) -> Option<When> {
    let w = when(&p.value, p.param("TZID"), zones)?;
    // VALUE=DATE with a time anyway: the day.
    match (p.param("VALUE"), &w) {
        (Some(v), When::Local(dt) | When::Zoned(dt, _)) if v.eq_ignore_ascii_case("DATE") => {
            Some(When::Date(dt.date()))
        }
        _ => Some(w),
    }
}

/// `PT1H30M`, `P1D`, `-PT15M`: seconds.
fn duration(v: &str) -> Option<i64> {
    let v = v.trim();
    let (sign, v) = match v.strip_prefix('-') {
        Some(r) => (-1, r),
        None => (1, v.strip_prefix('+').unwrap_or(v)),
    };
    let v = v.strip_prefix('P')?;
    let (mut total, mut n, mut time) = (0i64, String::new(), false);
    for c in v.chars() {
        match c {
            '0'..='9' => n.push(c),
            'T' => time = true,
            _ => {
                let x: i64 = n.parse().ok()?;
                n.clear();
                total += x * match (c, time) {
                    ('W', _) => 7 * 86_400,
                    ('D', _) => 86_400,
                    ('H', true) => 3600,
                    ('M', true) => 60,
                    ('S', true) => 1,
                    _ => return None,
                };
            }
        }
    }
    n.is_empty().then_some(sign * total)
}

fn weekday(s: &str) -> Option<Weekday> {
    Some(match s {
        "MO" => Weekday::Monday,
        "TU" => Weekday::Tuesday,
        "WE" => Weekday::Wednesday,
        "TH" => Weekday::Thursday,
        "FR" => Weekday::Friday,
        "SA" => Weekday::Saturday,
        "SU" => Weekday::Sunday,
        _ => return None,
    })
}

/// An RRULE. `start` gives UNTIL's zone when it has none.
fn rule(v: &str, tzid: Option<&str>, zones: &[(String, i32)]) -> Option<Rule> {
    let mut r = Rule {
        freq: Freq::Daily,
        interval: 1,
        count: None,
        until: None,
        by_day: Vec::new(),
        by_month_day: Vec::new(),
        by_month: Vec::new(),
        by_set_pos: Vec::new(),
        week_start: Weekday::Monday,
    };
    let mut freq = None;
    for part in v.split(';') {
        let Some((k, val)) = part.split_once('=') else {
            continue;
        };
        let val = val.trim().to_ascii_uppercase();
        let list = || val.split(',').map(str::trim).filter(|s| !s.is_empty());
        match k.trim().to_ascii_uppercase().as_str() {
            "FREQ" => {
                freq = Some(match val.as_str() {
                    "DAILY" => Freq::Daily,
                    "WEEKLY" => Freq::Weekly,
                    "MONTHLY" => Freq::Monthly,
                    "YEARLY" => Freq::Yearly,
                    // Hourly and the like aren't meetings people keep.
                    _ => return None,
                })
            }
            "INTERVAL" => r.interval = num::<u32>(&val).filter(|n| *n > 0)?.min(1000),
            "COUNT" => r.count = Some(num::<u32>(&val)?),
            "UNTIL" => r.until = Some(when(&val, tzid, zones)?),
            "BYDAY" => {
                for d in list() {
                    let cut = d.len().checked_sub(2)?;
                    let n = match &d[..cut] {
                        "" => None,
                        x => Some(num::<i8>(x).filter(|n| *n != 0 && n.abs() <= 53)?),
                    };
                    r.by_day.push((n, weekday(&d[cut..])?));
                }
            }
            "BYMONTHDAY" => {
                for d in list() {
                    r.by_month_day
                        .push(num::<i8>(d).filter(|n| *n != 0 && n.abs() <= 31)?);
                }
            }
            "BYMONTH" => {
                for m in list() {
                    r.by_month
                        .push(num::<i8>(m).filter(|n| (1..=12).contains(n))?);
                }
            }
            "BYSETPOS" => {
                for p in list() {
                    r.by_set_pos
                        .push(num::<i32>(p).filter(|n| *n != 0 && n.abs() <= 366)?);
                }
            }
            "WKST" => r.week_start = weekday(&val)?,
            _ => {}
        }
    }
    r.freq = freq?;
    Some(r)
}

/// Every event in `text`.
pub(crate) fn parse(text: &str) -> Result<Vec<Raw>, ParseError> {
    let lines = unfold(text.strip_prefix('\u{feff}').unwrap_or(text));
    if !lines
        .iter()
        .any(|l| l.trim().eq_ignore_ascii_case("BEGIN:VCALENDAR"))
    {
        return Err(ParseError::NotACalendar);
    }
    // First the zones the file defines (they may come after the events).
    let mut zones: Vec<(String, i32)> = Vec::new();
    let (mut path, mut tzid, mut standard): (Vec<String>, Option<String>, Option<i32>) =
        (Vec::new(), None, None);
    for p in lines.iter().filter_map(|l| prop(l)) {
        match p.name.as_str() {
            "BEGIN" => path.push(p.value.trim().to_ascii_uppercase()),
            "END" => {
                if path.pop().as_deref() == Some("VTIMEZONE") {
                    if let (Some(id), Some(off)) = (tzid.take(), standard.take()) {
                        zones.push((id, off));
                    }
                }
            }
            "TZID" if path.last().map(String::as_str) == Some("VTIMEZONE") => {
                tzid = Some(p.value.trim().to_string())
            }
            "TZOFFSETTO" if path.last().map(String::as_str) == Some("STANDARD") => {
                standard = offset(&p.value)
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    let mut props: Vec<Prop> = Vec::new();
    path.clear();
    for p in lines.iter().filter_map(|l| prop(l)) {
        match p.name.as_str() {
            "BEGIN" => {
                path.push(p.value.trim().to_ascii_uppercase());
                if path.last().map(String::as_str) == Some("VEVENT") {
                    props.clear();
                }
            }
            "END" => {
                if path.pop().as_deref() == Some("VEVENT") {
                    if let Some(e) = event(&props, &zones) {
                        if out.len() == MAX_EVENTS {
                            return Err(ParseError::TooMany);
                        }
                        out.push(e);
                    }
                }
            }
            _ if path.last().map(String::as_str) == Some("VEVENT") => props.push(p),
            _ => {}
        }
    }
    Ok(out)
}

/// `+0100`, `-0530`: seconds.
fn offset(v: &str) -> Option<i32> {
    let v = v.trim();
    let (sign, rest) = match v.as_bytes().first()? {
        b'+' => (1, &v[1..]),
        b'-' => (-1, &v[1..]),
        _ => (1, v),
    };
    let h: i32 = num(rest.get(..2)?)?;
    let m: i32 = num(rest.get(2..4)?)?;
    let s: i32 = rest.get(4..6).and_then(num).unwrap_or(0);
    Some(sign * (h * 3600 + m * 60 + s))
}

fn event(props: &[Prop], zones: &[(String, i32)]) -> Option<Raw> {
    let get = |n: &str| props.iter().find(|p| p.name == n);
    let start_p = get("DTSTART")?;
    let start = when_of(start_p, zones)?;
    let mut e = Raw {
        uid: get("UID")
            .map(|p| p.value.trim().to_string())
            .unwrap_or_default(),
        title: get("SUMMARY").map(|p| text(&p.value)).unwrap_or_default(),
        location: get("LOCATION").map(|p| text(&p.value)).unwrap_or_default(),
        description: get("DESCRIPTION")
            .map(|p| text(&p.value))
            .unwrap_or_default(),
        links: Vec::new(),
        start,
        end: get("DTEND").and_then(|p| when_of(p, zones)),
        duration: get("DURATION").and_then(|p| duration(&p.value)),
        rule: get("RRULE").and_then(|p| rule(&p.value, start_p.param("TZID"), zones)),
        exdates: Vec::new(),
        recurrence_id: get("RECURRENCE-ID").and_then(|p| when_of(p, zones)),
        cancelled: get("STATUS").is_some_and(|p| p.value.trim().eq_ignore_ascii_case("CANCELLED")),
    };
    for p in props {
        match p.name.as_str() {
            "EXDATE" => {
                for v in p.value.split(',') {
                    let one = Prop {
                        name: String::new(),
                        params: p.params.clone(),
                        value: v.to_string(),
                    };
                    e.exdates.extend(when_of(&one, zones));
                }
            }
            "URL"
            | "X-MICROSOFT-SKYPETEAMSMEETINGURL"
            | "X-MICROSOFT-ONLINEMEETINGCONFLINK"
            | "X-MICROSOFT-ONLINEMEETINGEXTERNALLINK"
            | "X-GOOGLE-CONFERENCE"
            | "CONFERENCE" => e.links.push(text(&p.value)),
            _ => {}
        }
    }
    Some(e)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_values() {
        assert_eq!(duration("PT1H30M"), Some(5400));
        assert_eq!(duration("P1D"), Some(86_400));
        assert_eq!(duration("-PT15M"), Some(-900));
        assert_eq!(duration("P2W"), Some(14 * 86_400));
        assert_eq!(duration("PT1X"), None);
        assert_eq!(offset("+0530"), Some(5 * 3600 + 1800));
        assert_eq!(offset("-0800"), Some(-8 * 3600));
        assert_eq!(text("a\\, b\\; c\\nd\\\\e"), "a, b; c\nd\\e");
        let p =
            prop("DTSTART;TZID=\"W. Europe: Standard\";VALUE=DATE-TIME:20261212T093000").unwrap();
        assert_eq!(p.name, "DTSTART");
        assert_eq!(p.param("TZID"), Some("W. Europe: Standard"));
        assert_eq!(p.value, "20261212T093000");
        assert!(matches!(when("20261212", None, &[]), Some(When::Date(_))));
        assert!(matches!(
            when("20261212T093000Z", None, &[]),
            Some(When::At(_))
        ));
        assert!(matches!(
            when("20261212T093000", None, &[]),
            Some(When::Local(_))
        ));
        assert!(matches!(
            when("20261212T093000", Some("Europe/Berlin"), &[]),
            Some(When::Zoned(..))
        ));
        assert!(when("2026121", None, &[]).is_none());
    }

    #[test]
    fn reads_rules() {
        let r = rule(
            "FREQ=MONTHLY;INTERVAL=2;BYDAY=2TU,-1FR;COUNT=5;WKST=SU",
            None,
            &[],
        )
        .unwrap();
        assert_eq!(r.freq, Freq::Monthly);
        assert_eq!(r.interval, 2);
        assert_eq!(r.count, Some(5));
        assert_eq!(
            r.by_day,
            vec![(Some(2), Weekday::Tuesday), (Some(-1), Weekday::Friday)]
        );
        assert_eq!(r.week_start, Weekday::Sunday);
        assert!(rule("FREQ=HOURLY", None, &[]).is_none());
        assert!(rule("INTERVAL=2", None, &[]).is_none());
        assert!(rule("FREQ=DAILY;INTERVAL=0", None, &[]).is_none());
    }

    #[test]
    fn folded_lines_and_nested_alarms() {
        let ics = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:1\r\nSUMMARY:Plan\r\n ning\r\nDTSTART:20261212T090000Z\r\nBEGIN:VALARM\r\nDESCRIPTION:Alarm\r\nEND:VALARM\r\nDESCRIPTION:The real one\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let e = parse(ics).unwrap();
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].title, "Planning");
        assert_eq!(e[0].description, "The real one");
        assert_eq!(parse("hello").unwrap_err(), ParseError::NotACalendar);
    }
}
