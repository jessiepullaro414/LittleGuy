mod common;

use common::{at, local, now, tz};
use littleguy_jobs::{parse_schedule, Days, Schedule, TimeOfDay};
use littleguy_work::jiff::Timestamp;

fn parse(s: &str) -> Schedule {
    parse_schedule(s, now(), &tz()).unwrap_or_else(|e| panic!("{s}: {e}"))
}

fn err(s: &str) -> String {
    parse_schedule(s, now(), &tz()).unwrap_err()
}

fn describe(s: &str) -> String {
    parse(s).describe(&tz())
}

fn next(s: &Schedule, after: Timestamp) -> String {
    local(s.next_run(after, &tz()).expect("a next run"))
}

/// The next `n` runs after `after`, local.
fn runs(s: &Schedule, after: Timestamp, n: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut t = after;
    for _ in 0..n {
        t = s.next_run(t, &tz()).expect("a next run");
        out.push(local(t));
    }
    out
}

#[test]
fn required_phrases() {
    // Now is Wed 2026-12-09 10:30 New York.
    let s = parse("every day at 5pm");
    assert_eq!(s.describe(&tz()), "Every day at 17:00");
    assert_eq!(next(&s, now()), "2026-12-09T17:00");

    let s = parse("every weekday at 8:30");
    assert_eq!(s.describe(&tz()), "Weekdays at 08:30");
    assert_eq!(
        runs(&s, now(), 3),
        ["2026-12-10T08:30", "2026-12-11T08:30", "2026-12-14T08:30"]
    );

    let s = parse("every monday and thursday at 9am");
    assert_eq!(s.describe(&tz()), "Every Mon and Thu at 09:00");
    assert_eq!(
        runs(&s, now(), 3),
        ["2026-12-10T09:00", "2026-12-14T09:00", "2026-12-17T09:00"]
    );

    let s = parse("every 2 hours");
    assert_eq!(s.describe(&tz()), "Every 2 hours");
    assert_eq!(runs(&s, now(), 2), ["2026-12-09T12:30", "2026-12-09T14:30"]);

    let s = parse("every 30 minutes on weekdays between 9am and 5pm");
    assert_eq!(s.describe(&tz()), "Every 30 min on weekdays, 09:00-17:00");
    assert_eq!(next(&s, now()), "2026-12-09T11:00");
    assert_eq!(next(&s, at(2026, 12, 9, 16, 59)), "2026-12-09T17:00");
    assert_eq!(next(&s, at(2026, 12, 9, 17, 0)), "2026-12-10T09:00");
    // Friday evening: Monday morning.
    assert_eq!(next(&s, at(2026, 12, 11, 17, 10)), "2026-12-14T09:00");

    let s = parse("on the 1st of every month at 9am");
    assert_eq!(s.describe(&tz()), "Monthly on the 1st at 09:00");
    assert_eq!(
        runs(&s, now(), 3),
        ["2027-01-01T09:00", "2027-02-01T09:00", "2027-03-01T09:00"]
    );

    let s = parse("tomorrow at 9am");
    assert!(s.is_one_off());
    assert_eq!(s.describe(&tz()), "Once, Thu 10 Dec 2026 09:00");
    assert_eq!(next(&s, now()), "2026-12-10T09:00");
    assert_eq!(s.next_run(at(2026, 12, 10, 9, 0), &tz()), None);

    let s = parse("dec 12 at 3pm");
    assert_eq!(next(&s, now()), "2026-12-12T15:00");
    assert_eq!(s.describe(&tz()), "Once, Sat 12 Dec 2026 15:00");
}

#[test]
fn more_phrases() {
    assert_eq!(describe("daily at noon"), "Every day at 12:00");
    assert_eq!(describe("weekdays at 8:30"), "Weekdays at 08:30");
    assert_eq!(describe("on weekends at 10am"), "Weekends at 10:00");
    assert_eq!(describe("every day at midnight"), "Every day at 00:00");
    assert_eq!(describe("every hour"), "Every hour");
    assert_eq!(describe("hourly"), "Every hour");
    assert_eq!(describe("every 90 minutes"), "Every 90 min");
    assert_eq!(describe("every half hour"), "Every 30 min");
    assert_eq!(
        describe("every mon, wed and fri at 9am and 5pm"),
        "Every Mon, Wed and Fri at 09:00 and 17:00"
    );
    assert_eq!(describe("Every Tuesday at 17:15"), "Every Tue at 17:15");
    assert_eq!(
        describe("every month on the 15th at 9am"),
        "Monthly on the 15th at 09:00"
    );
    assert_eq!(
        describe("monthly on the 2nd at 08:00"),
        "Monthly on the 2nd at 08:00"
    );
    assert_eq!(
        describe("every hour between 9am and 5pm"),
        "Every hour, 09:00-17:00"
    );
    assert_eq!(
        describe("every 15 minutes on mondays"),
        "Every 15 min on Mon"
    );
    assert_eq!(
        describe("once tomorrow at 8:30"),
        "Once, Thu 10 Dec 2026 08:30"
    );
    assert_eq!(describe("fri 3pm"), "Once, Fri 11 Dec 2026 15:00");
    assert_eq!(describe("at 4pm"), "Once, Wed 9 Dec 2026 16:00");
    assert_eq!(describe("in 2 hours"), "Once, Wed 9 Dec 2026 12:30");
    assert_eq!(
        parse("every weekday at 9am and 9am"),
        Schedule::Weekly {
            days: Days::WEEKDAYS,
            times: vec![TimeOfDay::new(9, 0).unwrap()]
        }
    );
    // Stored form round-trips.
    let s = parse("every 30 minutes on weekdays between 9am and 5pm");
    assert_eq!(Schedule::from_json(&s.to_json()).unwrap(), s);
}

#[test]
fn refuses_to_guess() {
    assert!(err("every day").contains("At what time"));
    assert!(err("every weekday").contains("At what time"));
    assert!(err("every day at 5").contains("am or pm"));
    assert!(err("every weekday at 2:30").contains("afternoon"));
    assert!(err("every 2 days at 9am").contains("name them"));
    assert!(err("every other day at 9am").contains("Every other"));
    assert!(err("every 2 minutes").contains("too often"));
    assert!(err("every 5").contains("what"));
    assert!(err("every 30 minutes between 5pm and 9am").contains("end after it starts"));
    assert!(err("every 30 minutes at 9am").contains("all day"));
    assert!(err("on the 31st of every month at 9am").contains("Not every month"));
    assert!(err("every month at 9am").contains("Which day"));
    assert!(err("every month on the last day at 9am").contains("last day"));
    assert!(err("on the 1st at 9am").contains("Of every month"));
    assert!(err("tomorrow").contains("At what time"));
    assert!(
        err("yesterday at 9am").contains("don't understand")
            || err("yesterday at 9am").contains("passed")
    );
    assert!(err("today at 9am").contains("passed"));
    assert!(err("3/4 at 9am").contains("day/month"));
    assert!(err("whenever").contains("don't understand"));
    assert!(err("").contains("When should it run"));
    assert!(err("at 9am every day").contains("time last"));
    assert!(err("every week").contains("Which day"));
    assert!(err("every year").contains("Yearly"));
    assert!(err("every 30 minutes between 9am").contains("Until when"));
}

#[test]
fn dst_spring_forward() {
    // 2027-03-14: New York goes 02:00 EST -> 03:00 EDT.
    let before = at(2027, 3, 13, 12, 0);
    let s = parse_schedule("every day at 2:30am", before, &tz()).unwrap();
    let t = s.next_run(before, &tz()).unwrap();
    // 02:30 doesn't exist that day: it runs at the same offset after, 03:30.
    assert_eq!(local(t), "2027-03-14T03:30");
    assert_eq!(t.to_string(), "2027-03-14T07:30:00Z");
    assert_eq!(next(&s, t), "2027-03-15T02:30");

    // A daily 9am stays at 9am local; the gap between runs is 23 hours.
    let s = parse_schedule("every day at 9am", before, &tz()).unwrap();
    let a = s.next_run(at(2027, 3, 13, 8, 0), &tz()).unwrap();
    let b = s.next_run(a, &tz()).unwrap();
    assert_eq!(
        (local(a).as_str(), local(b).as_str()),
        ("2027-03-13T09:00", "2027-03-14T09:00")
    );
    assert_eq!(b.as_millisecond() - a.as_millisecond(), 23 * 3_600_000);

    // Slots inside the gap move forward and do not run twice.
    let s = parse_schedule("every 30 minutes between 1am and 4am", before, &tz()).unwrap();
    assert_eq!(
        runs(&s, at(2027, 3, 14, 1, 0), 5),
        [
            "2027-03-14T01:30",
            "2027-03-14T03:00",
            "2027-03-14T03:30",
            "2027-03-14T04:00",
            "2027-03-15T01:00"
        ]
    );

    // A one-off inside the gap is refused.
    let e = parse_schedule("mar 14 2027 at 2:30am", before, &tz()).unwrap_err();
    assert!(e.contains("doesn't exist"), "{e}");
}

#[test]
fn dst_fall_back() {
    // 2026-11-01: New York goes 02:00 EDT -> 01:00 EST; 01:30 happens twice.
    let before = at(2026, 10, 31, 12, 0);
    let s = parse_schedule("every day at 1:30am", before, &tz()).unwrap();
    let t = s.next_run(before, &tz()).unwrap();
    // The first 01:30 (EDT), once.
    assert_eq!(t.to_string(), "2026-11-01T05:30:00Z");
    assert_eq!(next(&s, t), "2026-11-02T01:30");

    // Wall-clock slots run once through the repeated hour.
    let s = parse_schedule("every 30 minutes between 1am and 3am", before, &tz()).unwrap();
    let a = s.next_run(at(2026, 11, 1, 0, 59), &tz()).unwrap();
    assert_eq!(a.to_string(), "2026-11-01T05:00:00Z"); // 01:00 EDT
    let b = s.next_run(a, &tz()).unwrap();
    assert_eq!(b.to_string(), "2026-11-01T05:30:00Z"); // 01:30 EDT
    let c = s.next_run(b, &tz()).unwrap();
    assert_eq!(c.to_string(), "2026-11-01T07:00:00Z"); // 02:00 EST
                                                       // Also when asked from inside the repeated hour.
    let d = s
        .next_run("2026-11-01T06:10:00Z".parse().unwrap(), &tz())
        .unwrap();
    assert_eq!(d, c);

    // Elapsed intervals ignore the clock change: exactly 2 hours apart.
    let s = parse_schedule("every 2 hours", at(2026, 11, 1, 0, 0), &tz()).unwrap();
    let a = s.next_run(at(2026, 11, 1, 0, 0), &tz()).unwrap();
    let b = s.next_run(a, &tz()).unwrap();
    assert_eq!(b.as_millisecond() - a.as_millisecond(), 2 * 3_600_000);
    // 00:00 EDT + 2 h is the second 01:00 (EST), then 03:00.
    assert_eq!(a.to_string(), "2026-11-01T06:00:00Z");
    assert_eq!(
        (local(a).as_str(), local(b).as_str()),
        ("2026-11-01T01:00", "2026-11-01T03:00")
    );

    // A one-off in the repeated hour is refused.
    let e = parse_schedule("nov 1 at 1:30am", before, &tz()).unwrap_err();
    assert!(e.contains("happens twice"), "{e}");
}

#[test]
fn interval_anchor_works_backwards_too() {
    let s = parse_schedule("every 2 hours", at(2026, 12, 9, 10, 0), &tz()).unwrap();
    // Before the anchor: the earliest slot after the given time.
    assert_eq!(next(&s, at(2026, 12, 9, 5, 0)), "2026-12-09T06:00");
    assert_eq!(next(&s, at(2026, 12, 9, 9, 59)), "2026-12-09T10:00");
    assert_eq!(next(&s, at(2026, 12, 9, 10, 0)), "2026-12-09T12:00");
}

#[test]
fn other_zones() {
    // The same schedule read in another zone gives that zone's local time.
    let tokyo = littleguy_work::jiff::tz::TimeZone::get("Asia/Tokyo").unwrap();
    let s = parse("every day at 5pm");
    let t = s.next_run(now(), &tokyo).unwrap();
    let dt = tokyo.to_datetime(t);
    assert_eq!((dt.hour(), dt.minute()), (17, 0));
}
