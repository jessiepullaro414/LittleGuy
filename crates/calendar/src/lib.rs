//! Meetings from an iCalendar (.ics) file or link (docs/calendar.md).
//!
//! - [`parse`] reads the events: DTSTART/DTEND/DURATION with TZID (IANA or
//!   Windows names, or the file's own VTIMEZONE), whole days, RRULE,
//!   EXDATE, RECURRENCE-ID (a moved or cancelled meeting) and STATUS.
//! - [`Calendar::between`] lays out the meetings in a stretch of time.
//! - [`join`] finds the Teams, Zoom, Meet or Webex link.
//!
//! Nothing here reaches the network or the disk.

mod ics;
pub mod join;
mod rrule;
pub mod zones;

pub use ics::ParseError;
pub use jiff;

use ics::{Raw, When};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use std::collections::HashSet;

/// One meeting (one time, for a repeating one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Meeting {
    pub uid: String,
    pub title: String,
    pub start: Timestamp,
    pub end: Timestamp,
    /// A whole day (or days): a holiday, a day off.
    pub all_day: bool,
    pub location: String,
    /// The Teams, Zoom, Meet or Webex link.
    pub join: Option<String>,
}

impl Meeting {
    /// The same meeting at the same time (for not nudging twice).
    pub fn key(&self) -> String {
        format!("{}@{}", self.uid, self.start.as_second())
    }
}

/// A calendar, read.
#[derive(Debug, Clone, Default)]
pub struct Calendar {
    events: Vec<Raw>,
}

/// Read a calendar file's events.
pub fn parse(text: &str) -> Result<Calendar, ParseError> {
    ics::parse(text).map(|events| Calendar { events })
}

impl Calendar {
    /// How many events (a repeating one counts once).
    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    /// The meetings that overlap `from..to`, by start. `local` is the user's
    /// zone, for times given without one and for whole days.
    pub fn between(&self, from: Timestamp, to: Timestamp, local: &TimeZone) -> Vec<Meeting> {
        // Times moved or cancelled one by one: (uid, the time it was).
        let moved: HashSet<(&str, i64)> = self
            .events
            .iter()
            .filter_map(|e| {
                Some((
                    e.uid.as_str(),
                    e.recurrence_id.as_ref()?.ts(local).as_second(),
                ))
            })
            .collect();
        let mut out = Vec::new();
        for e in &self.events {
            if e.cancelled {
                continue;
            }
            let (first, zone) = e.start.civil(local);
            let starts = match (&e.rule, &e.recurrence_id) {
                (Some(r), None) => rrule::starts(r, first, &zone, local, to),
                _ => vec![first],
            };
            let all_day = e.start.is_date();
            let length = length(e, local);
            for dt in starts {
                let start = if all_day {
                    local.to_timestamp(dt).unwrap_or_default()
                } else {
                    zone.to_timestamp(dt).unwrap_or_default()
                };
                let end = match all_day {
                    true => local
                        .to_timestamp(dt.saturating_add(SignedDuration::from_secs(length)))
                        .unwrap_or(start),
                    false => start
                        .saturating_add(SignedDuration::from_secs(length))
                        .unwrap_or(start),
                };
                let overlaps = start < to && (end > from || (end == start && start >= from));
                if !overlaps {
                    continue;
                }
                if e.rule.is_some() && e.recurrence_id.is_none() {
                    let was = zone.to_timestamp(dt).unwrap_or_default();
                    if moved.contains(&(e.uid.as_str(), was.as_second()))
                        || e.exdates.iter().any(|x| match x {
                            When::Date(d) => *d == dt.date(),
                            x => x.ts(local) == was,
                        })
                    {
                        continue;
                    }
                }
                out.push(Meeting {
                    uid: e.uid.clone(),
                    title: match e.title.trim() {
                        "" => "(no title)".into(),
                        t => t.to_string(),
                    },
                    start,
                    end,
                    all_day,
                    location: e.location.trim().to_string(),
                    join: join::find(
                        &e.links
                            .iter()
                            .map(String::as_str)
                            .chain([e.location.as_str(), e.description.as_str()])
                            .collect::<Vec<_>>(),
                    ),
                });
            }
        }
        out.sort_by(|a, b| (a.start, &a.title).cmp(&(b.start, &b.title)));
        out
    }
}

/// How long the event is, in seconds (for a whole day: as civil time).
fn length(e: &Raw, local: &TimeZone) -> i64 {
    if let Some(d) = e.duration {
        return d.max(0);
    }
    match (&e.start, &e.end) {
        (When::Date(s), Some(When::Date(t))) => (t.duration_since(*s).as_secs()).max(86_400),
        (When::Date(_), _) => 86_400,
        (s, Some(t)) => (t.ts(local).as_second() - s.ts(local).as_second()).max(0),
        _ => 0,
    }
}

#[cfg(test)]
mod tests;
