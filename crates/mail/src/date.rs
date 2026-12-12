//! OLE dates (what Outlook gives: days since 1899-12-30, local time, the
//! fraction is the time of day), to and from calendar dates.

/// Days from 1970-01-01 to the date (proleptic Gregorian).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The date `z` days after 1970-01-01.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (
        if m <= 2 {
            yoe + era * 400 + 1
        } else {
            yoe + era * 400
        },
        m,
        d,
    )
}

/// 1899-12-30 counted from 1970-01-01.
const OLE_ZERO: i64 = -25_569;

/// The OLE date of a calendar date and time.
pub fn ole(y: i64, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> f64 {
    (days_from_civil(y, mo, d) - OLE_ZERO) as f64 + (h * 3600 + mi * 60 + s) as f64 / 86_400.0
}

/// Year, month, day, hour, minute and weekday (0 = Monday) of an OLE date,
/// to the nearest minute.
pub fn parts(date: f64) -> (i64, u32, u32, u32, u32, usize) {
    let minutes = (date * 1440.0).round() as i64;
    let day = minutes.div_euclid(1440);
    let of_day = minutes.rem_euclid(1440);
    let unix_day = day + OLE_ZERO;
    let (y, m, d) = civil_from_days(unix_day);
    // 1970-01-01 was a Thursday.
    let wd = (unix_day + 3).rem_euclid(7) as usize;
    (y, m, d, (of_day / 60) as u32, (of_day % 60) as u32, wd)
}

const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

/// `Fri 2026-12-12 09:14`.
pub fn show(date: f64) -> String {
    if !date.is_finite() || date <= 0.0 {
        return "(no date)".into();
    }
    let (y, m, d, h, mi, wd) = parts(date);
    format!("{} {y:04}-{m:02}-{d:02} {h:02}:{mi:02}", WEEKDAYS[wd])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_dates() {
        // Outlook's own anchors: 1 is 1899-12-31, 25569 is 1970-01-01.
        assert_eq!(ole(1899, 12, 31, 0, 0, 0), 1.0);
        assert_eq!(ole(1970, 1, 1, 0, 0, 0), 25_569.0);
        assert_eq!(ole(1900, 3, 1, 12, 0, 0), 61.5);
        assert_eq!(show(ole(2026, 12, 12, 9, 14, 0)), "Sat 2026-12-12 09:14");
        assert_eq!(show(ole(2024, 2, 29, 23, 59, 0)), "Thu 2024-02-29 23:59");
        assert_eq!(show(ole(2027, 1, 1, 0, 0, 0)), "Fri 2027-01-01 00:00");
        assert_eq!(show(0.0), "(no date)");
    }

    #[test]
    fn round_trip_every_day_for_years() {
        let start = days_from_civil(1999, 1, 1);
        for z in start..start + 365 * 40 {
            let (y, m, d) = civil_from_days(z);
            assert_eq!(days_from_civil(y, m, d), z);
            let (y2, m2, d2, h, mi, _) = parts(ole(y, m, d, 17, 45, 0));
            assert_eq!((y2, m2, d2, h, mi), (y, m, d, 17, 45));
        }
    }
}
