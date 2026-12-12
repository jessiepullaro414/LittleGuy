use super::*;
use jiff::civil::datetime;

fn at(tz: &TimeZone, y: i16, mo: i8, d: i8, h: i8, mi: i8) -> Timestamp {
    tz.to_timestamp(datetime(y, mo, d, h, mi, 0, 0)).unwrap()
}

/// As Outlook publishes one: Windows zone names, a VTIMEZONE, a weekly
/// meeting with one week moved and one skipped, and a Teams link.
const OUTLOOK: &str = "BEGIN:VCALENDAR\r
PRODID:-//Microsoft Corporation//Outlook 16.0 MIMEDIR//EN\r
VERSION:2.0\r
BEGIN:VTIMEZONE\r
TZID:Eastern Standard Time\r
BEGIN:STANDARD\r
DTSTART:16011104T020000\r
RRULE:FREQ=YEARLY;BYDAY=1SU;BYMONTH=11\r
TZOFFSETFROM:-0400\r
TZOFFSETTO:-0500\r
END:STANDARD\r
BEGIN:DAYLIGHT\r
DTSTART:16010311T020000\r
RRULE:FREQ=YEARLY;BYDAY=2SU;BYMONTH=3\r
TZOFFSETFROM:-0500\r
TZOFFSETTO:-0400\r
END:DAYLIGHT\r
END:VTIMEZONE\r
BEGIN:VEVENT\r
UID:weekly-1\r
SUMMARY:Team sync\r
DTSTART;TZID=Eastern Standard Time:20261201T093000\r
DTEND;TZID=Eastern Standard Time:20261201T100000\r
RRULE:FREQ=WEEKLY;BYDAY=TU,TH;UNTIL=20270131T050000Z\r
EXDATE;TZID=Eastern Standard Time:20261215T093000\r
DESCRIPTION:Join the meeting now<https://teams.microsoft.com/l/meetup-join/19%3a\r
 meeting_abc%40thread.v2/0?context=%7b%7d>\\nMeeting ID: 123\r
LOCATION:Microsoft Teams Meeting\r
END:VEVENT\r
BEGIN:VEVENT\r
UID:weekly-1\r
RECURRENCE-ID;TZID=Eastern Standard Time:20261217T093000\r
SUMMARY:Team sync (moved)\r
DTSTART;TZID=Eastern Standard Time:20261217T140000\r
DTEND;TZID=Eastern Standard Time:20261217T143000\r
END:VEVENT\r
BEGIN:VEVENT\r
UID:cancelled-1\r
SUMMARY:Called off\r
STATUS:CANCELLED\r
DTSTART;TZID=Eastern Standard Time:20261217T110000\r
DTEND;TZID=Eastern Standard Time:20261217T120000\r
END:VEVENT\r
BEGIN:VEVENT\r
UID:holiday\r
SUMMARY:Day off\r
DTSTART;VALUE=DATE:20261224\r
DTEND;VALUE=DATE:20261226\r
END:VEVENT\r
END:VCALENDAR\r
";

#[test]
fn an_outlook_calendar() {
    let ny = TimeZone::get("America/New_York").unwrap();
    let cal = parse(OUTLOOK).unwrap();
    assert_eq!(cal.len(), 4);
    // A Tuesday: the meeting, with its link.
    let day = |d: i8| {
        cal.between(
            at(&ny, 2026, 12, d, 0, 0),
            at(&ny, 2026, 12, d + 1, 0, 0),
            &ny,
        )
    };
    let tue = day(8);
    assert_eq!(tue.len(), 1);
    assert_eq!(tue[0].title, "Team sync");
    assert_eq!(tue[0].start, at(&ny, 2026, 12, 8, 9, 30));
    assert_eq!(tue[0].end, at(&ny, 2026, 12, 8, 10, 0));
    assert_eq!(
        tue[0].join.as_deref(),
        Some("https://teams.microsoft.com/l/meetup-join/19%3ameeting_abc%40thread.v2/0?context=%7b%7d")
    );
    // Skipped.
    assert!(day(15).is_empty());
    // Moved to the afternoon; the cancelled one isn't there.
    let thu = day(17);
    assert_eq!(thu.len(), 1, "{thu:?}");
    assert_eq!(thu[0].title, "Team sync (moved)");
    assert_eq!(thu[0].start, at(&ny, 2026, 12, 17, 14, 0));
    // Two days off, in the user's own zone.
    let off = day(25);
    assert_eq!(off.len(), 1);
    assert!(off[0].all_day);
    assert_eq!(off[0].start, at(&ny, 2026, 12, 24, 0, 0));
    assert_eq!(off[0].end, at(&ny, 2026, 12, 26, 0, 0));
    // UNTIL ends it.
    let feb = cal.between(at(&ny, 2027, 2, 1, 0, 0), at(&ny, 2027, 3, 1, 0, 0), &ny);
    assert!(feb.is_empty(), "{feb:?}");
    // Seen from another zone, the same moment.
    let london = TimeZone::get("Europe/London").unwrap();
    let there = cal.between(
        at(&london, 2026, 12, 8, 0, 0),
        at(&london, 2026, 12, 9, 0, 0),
        &london,
    );
    assert_eq!(there[0].start, at(&london, 2026, 12, 8, 14, 30));
}

/// As Google gives one: UTC times, COUNT, and a Meet link of its own.
const GOOGLE: &str = "BEGIN:VCALENDAR
VERSION:2.0
BEGIN:VEVENT
DTSTART:20261207T150000Z
DTEND:20261207T153000Z
RRULE:FREQ=DAILY;COUNT=3
UID:abc@google.com
SUMMARY:Stand-up
X-GOOGLE-CONFERENCE:https://meet.google.com/abc-defg-hij
END:VEVENT
BEGIN:VEVENT
DTSTART;TZID=Europe/Berlin:20261208T100000
DURATION:PT45M
UID:two@google.com
SUMMARY:Review\\, with notes
LOCATION:https://example.zoom.us/j/123456789
END:VEVENT
END:VCALENDAR
";

#[test]
fn a_google_calendar() {
    let utc = TimeZone::UTC;
    let cal = parse(GOOGLE).unwrap();
    let all = cal.between(
        at(&utc, 2026, 12, 1, 0, 0),
        at(&utc, 2027, 1, 1, 0, 0),
        &utc,
    );
    let titles: Vec<&str> = all.iter().map(|m| m.title.as_str()).collect();
    assert_eq!(
        titles,
        ["Stand-up", "Review, with notes", "Stand-up", "Stand-up"]
    );
    assert_eq!(
        all[0].join.as_deref(),
        Some("https://meet.google.com/abc-defg-hij")
    );
    let review = &all[1];
    assert_eq!(review.start, at(&utc, 2026, 12, 8, 9, 0));
    assert_eq!(review.end, at(&utc, 2026, 12, 8, 9, 45));
    assert_eq!(
        review.join.as_deref(),
        Some("https://example.zoom.us/j/123456789")
    );
    assert_ne!(all[0].key(), all[2].key());
}

#[test]
fn a_meeting_under_way_counts() {
    let utc = TimeZone::UTC;
    let cal = parse(GOOGLE).unwrap();
    let now = at(&utc, 2026, 12, 7, 15, 10);
    let on = cal.between(now, at(&utc, 2026, 12, 7, 16, 0), &utc);
    assert_eq!(on.len(), 1);
    assert!(on[0].start < now);
}
