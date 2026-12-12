//! When a repeating event happens (RRULE): DAILY, WEEKLY, MONTHLY and
//! YEARLY with INTERVAL, COUNT, UNTIL, BYDAY, BYMONTHDAY, BYMONTH and
//! BYSETPOS. Worked out in the event's own zone, so a 9:00 meeting stays at
//! 9:00 through a change of clocks.

use crate::ics::When;
use jiff::civil::{Date, DateTime, Weekday};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan};

/// Most periods looked through for one event.
const MAX_PERIODS: u32 = 20_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Freq {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

#[derive(Debug, Clone)]
pub(crate) struct Rule {
    pub freq: Freq,
    pub interval: u32,
    pub count: Option<u32>,
    pub until: Option<When>,
    /// (which one in the month or year, if said; the day)
    pub by_day: Vec<(Option<i8>, Weekday)>,
    pub by_month_day: Vec<i8>,
    pub by_month: Vec<i8>,
    pub by_set_pos: Vec<i32>,
    pub week_start: Weekday,
}

fn plus_days(d: Date, n: i64) -> Option<Date> {
    d.checked_add(n.days()).ok()
}

/// Day `n` of the month `d` is in, counting back from its end if negative.
fn month_day(d: Date, n: i8) -> Option<Date> {
    let len = d.days_in_month();
    let day = if n > 0 { n } else { len + 1 + n };
    (1..=len)
        .contains(&day)
        .then(|| Date::new(d.year(), d.month(), day).ok())
        .flatten()
}

/// The days of one month that the rule picks (before BYSETPOS).
fn in_month(r: &Rule, first_of: Date, start: Date) -> Vec<Date> {
    let mut days: Vec<Date> = Vec::new();
    if !r.by_day.is_empty() {
        for (n, wd) in &r.by_day {
            match n {
                Some(n) => days.extend(first_of.nth_weekday_of_month(*n, *wd).ok()),
                None => {
                    let mut d = first_of;
                    while d.month() == first_of.month() {
                        if d.weekday() == *wd {
                            days.push(d);
                        }
                        let Some(next) = plus_days(d, 1) else { break };
                        d = next;
                    }
                }
            }
        }
        if !r.by_month_day.is_empty() {
            let picked: Vec<Date> = r
                .by_month_day
                .iter()
                .filter_map(|n| month_day(first_of, *n))
                .collect();
            days.retain(|d| picked.contains(d));
        }
    } else if !r.by_month_day.is_empty() {
        days.extend(
            r.by_month_day
                .iter()
                .filter_map(|n| month_day(first_of, *n)),
        );
    } else {
        days.extend(month_day(first_of, start.day()));
    }
    days
}

/// The candidate days of period `k`, in order.
fn period(r: &Rule, start: Date, k: i64) -> Option<Vec<Date>> {
    let step = k * i64::from(r.interval);
    let mut days = match r.freq {
        Freq::Daily => {
            let d = plus_days(start, step)?;
            let day_ok = r.by_day.is_empty() || r.by_day.iter().any(|(_, w)| *w == d.weekday());
            let month_ok = r.by_month.is_empty() || r.by_month.contains(&d.month());
            match day_ok && month_ok {
                true => vec![d],
                false => vec![],
            }
        }
        Freq::Weekly => {
            let back = r.week_start.until(start.weekday());
            let week = plus_days(start, step * 7 - i64::from(back))?;
            let mut v: Vec<Date> = match r.by_day.is_empty() {
                true => vec![plus_days(
                    week,
                    i64::from(r.week_start.until(start.weekday())),
                )?],
                false => r
                    .by_day
                    .iter()
                    .filter_map(|(_, w)| plus_days(week, i64::from(r.week_start.until(*w))))
                    .collect(),
            };
            v.retain(|d| r.by_month.is_empty() || r.by_month.contains(&d.month()));
            v
        }
        Freq::Monthly => {
            let first_of = start.first_of_month().checked_add(step.months()).ok()?;
            if !r.by_month.is_empty() && !r.by_month.contains(&first_of.month()) {
                return Some(vec![]);
            }
            in_month(r, first_of, start)
        }
        Freq::Yearly => {
            let year = start.first_of_year().checked_add(step.years()).ok()?;
            let months: Vec<i8> = match r.by_month.is_empty() {
                true => vec![start.month()],
                false => r.by_month.clone(),
            };
            let mut v = Vec::new();
            for m in months {
                let first_of = Date::new(year.year(), m, 1).ok()?;
                v.extend(in_month(r, first_of, start));
            }
            v
        }
    };
    days.sort();
    days.dedup();
    if !r.by_set_pos.is_empty() {
        let n = days.len() as i32;
        let picked: Vec<Date> = r
            .by_set_pos
            .iter()
            .filter_map(|p| {
                let i = if *p > 0 { p - 1 } else { n + p };
                (0..n).contains(&i).then(|| days[i as usize])
            })
            .collect();
        days = picked;
        days.sort();
        days.dedup();
    }
    Some(days)
}

/// The starts of `r`'s occurrences that begin before `before`, in order.
/// `first` and `zone` are the event's DTSTART; `local` is the user's zone
/// (for UNTIL without one).
pub(crate) fn starts(
    r: &Rule,
    first: DateTime,
    zone: &TimeZone,
    local: &TimeZone,
    before: Timestamp,
) -> Vec<DateTime> {
    let mut out = Vec::new();
    let until = r.until.as_ref();
    let mut made = 0u32;
    'periods: for k in 0..MAX_PERIODS {
        let Some(days) = period(r, first.date(), i64::from(k)) else {
            break;
        };
        for d in days {
            let dt = d.to_datetime(first.time());
            if dt < first {
                continue;
            }
            if r.count.is_some_and(|c| made >= c) {
                break 'periods;
            }
            let at = zone.to_timestamp(dt).unwrap_or_default();
            let past_until = match until {
                Some(When::Date(u)) => d > *u,
                Some(u) => at > u.ts(local),
                None => false,
            };
            if past_until || at >= before {
                break 'periods;
            }
            made += 1;
            out.push(dt);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::{date, datetime};

    fn rule(freq: Freq) -> Rule {
        Rule {
            freq,
            interval: 1,
            count: None,
            until: None,
            by_day: vec![],
            by_month_day: vec![],
            by_month: vec![],
            by_set_pos: vec![],
            week_start: Weekday::Monday,
        }
    }

    fn days(r: &Rule, first: DateTime, n: usize) -> Vec<Date> {
        let far = Timestamp::from_second(4_000_000_000).unwrap();
        starts(r, first, &TimeZone::UTC, &TimeZone::UTC, far)
            .into_iter()
            .take(n)
            .map(|d| d.date())
            .collect()
    }

    #[test]
    fn weekly_on_two_days_every_other_week() {
        let mut r = rule(Freq::Weekly);
        r.interval = 2;
        r.by_day = vec![(None, Weekday::Monday), (None, Weekday::Thursday)];
        // A Wednesday start: that week's Thursday, then two weeks on.
        let got = days(&r, datetime(2026, 12, 2, 9, 0, 0, 0), 4);
        assert_eq!(
            got,
            [
                date(2026, 12, 3),
                date(2026, 12, 14),
                date(2026, 12, 17),
                date(2026, 12, 28)
            ]
        );
    }

    #[test]
    fn monthly_by_position_and_by_day_of_month() {
        let mut r = rule(Freq::Monthly);
        r.by_day = vec![(Some(-1), Weekday::Friday)];
        let got = days(&r, datetime(2026, 12, 25, 16, 0, 0, 0), 3);
        assert_eq!(
            got,
            [date(2026, 12, 25), date(2027, 1, 29), date(2027, 2, 26)]
        );
        // The 31st skips the months without one.
        let r = rule(Freq::Monthly);
        let got = days(&r, datetime(2027, 1, 31, 9, 0, 0, 0), 3);
        assert_eq!(
            got,
            [date(2027, 1, 31), date(2027, 3, 31), date(2027, 5, 31)]
        );
        // The last weekday of the month.
        let mut r = rule(Freq::Monthly);
        r.by_day = [
            Weekday::Monday,
            Weekday::Tuesday,
            Weekday::Wednesday,
            Weekday::Thursday,
            Weekday::Friday,
        ]
        .map(|w| (None, w))
        .to_vec();
        r.by_set_pos = vec![-1];
        let got = days(&r, datetime(2027, 1, 1, 9, 0, 0, 0), 2);
        assert_eq!(got, [date(2027, 1, 29), date(2027, 2, 26)]);
    }

    #[test]
    fn count_until_and_yearly() {
        let mut r = rule(Freq::Daily);
        r.count = Some(3);
        assert_eq!(days(&r, datetime(2026, 12, 30, 9, 0, 0, 0), 10).len(), 3);
        let mut r = rule(Freq::Daily);
        r.by_day = vec![(None, Weekday::Saturday)];
        r.until = Some(When::Date(date(2027, 1, 9)));
        let got = days(&r, datetime(2026, 12, 1, 9, 0, 0, 0), 10);
        assert_eq!(got.len(), 6, "{got:?}");
        let mut r = rule(Freq::Yearly);
        r.by_month = vec![11];
        r.by_day = vec![(Some(4), Weekday::Thursday)];
        let got = days(&r, datetime(2026, 11, 26, 12, 0, 0, 0), 2);
        assert_eq!(got, [date(2026, 11, 26), date(2027, 11, 25)]);
    }

    #[test]
    fn keeps_the_time_through_a_change_of_clocks() {
        let ny = TimeZone::get("America/New_York").unwrap();
        let r = rule(Freq::Weekly);
        let first = datetime(2027, 3, 8, 9, 0, 0, 0);
        let far = Timestamp::from_second(4_000_000_000).unwrap();
        let s = starts(&r, first, &ny, &ny, far);
        let hours: Vec<i64> = s[..2]
            .iter()
            .map(|d| ny.to_timestamp(*d).unwrap().as_second() % 86_400 / 3600)
            .collect();
        // 14:00 UTC before the clocks go forward on 14 March, 13:00 after.
        assert_eq!(hours, [14, 13]);
    }
}
