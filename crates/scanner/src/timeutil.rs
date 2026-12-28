//! Minimal UTC civil-date conversions (std has no calendar formatting).
//! Howard Hinnant's days-from-civil algorithm, both directions.

/// Days since 1970-01-01 for a proleptic Gregorian date.
pub(crate) fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub(crate) fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

pub(crate) fn unix_to_iso8601(unix: i64) -> String {
    let days = unix.div_euclid(86_400);
    let secs = unix.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        y,
        m,
        d,
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    )
}

pub(crate) fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Parse an X.509 UTCTime (`YYMMDDHHMMSSZ`, RFC 5280 pivot: YY < 50 is 20YY)
/// or GeneralizedTime (`YYYYMMDDHHMMSSZ`). Only the `Z` form is accepted;
/// offsets are rejected rather than silently misread.
pub(crate) fn parse_x509_time(tag: u8, text: &str) -> Option<i64> {
    let digits = text.strip_suffix('Z')?;
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (year, rest) = match tag {
        0x17 if digits.len() == 12 => {
            let yy: i64 = digits[..2].parse().ok()?;
            (if yy < 50 { 2000 + yy } else { 1900 + yy }, &digits[2..])
        }
        0x18 if digits.len() == 14 => (digits[..4].parse::<i64>().ok()?, &digits[4..]),
        _ => return None,
    };
    let num = |s: &str| s.parse::<i64>().ok();
    let (mo, d, h, mi, s) = (
        num(&rest[0..2])?,
        num(&rest[2..4])?,
        num(&rest[4..6])?,
        num(&rest[6..8])?,
        num(&rest[8..10])?,
    );
    if !(1..=12).contains(&mo) || h > 23 || mi > 59 || s > 60 {
        return None;
    }
    // Reject days that do not exist in the month (Feb 31, Apr 31,
    // Feb 29 in a non-leap year): days_from_civil would otherwise roll
    // them silently into the next month and misread cert validity.
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days_in_month = match mo {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        _ => 28,
    };
    if !(1..=days_in_month).contains(&d) {
        return None;
    }
    Some(days_from_civil(year, mo as u32, d as u32) * 86_400 + h * 3600 + mi * 60 + s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso8601_known_instants() {
        assert_eq!(unix_to_iso8601(0), "1970-01-01T00:00:00Z");
        assert_eq!(unix_to_iso8601(1_700_000_000), "2023-11-14T22:13:20Z");
        assert_eq!(unix_to_iso8601(-1), "1969-12-31T23:59:59Z");
        // Leap day.
        assert_eq!(unix_to_iso8601(1_709_164_800), "2024-02-29T00:00:00Z");
    }

    #[test]
    fn x509_time_parsing() {
        assert_eq!(parse_x509_time(0x17, "700101000000Z"), Some(0));
        // 2049 vs 1950 pivot.
        assert_eq!(
            unix_to_iso8601(parse_x509_time(0x17, "491231235959Z").unwrap()),
            "2049-12-31T23:59:59Z"
        );
        assert_eq!(
            unix_to_iso8601(parse_x509_time(0x17, "500101000000Z").unwrap()),
            "1950-01-01T00:00:00Z"
        );
        assert_eq!(
            parse_x509_time(0x18, "20231205221320Z"),
            Some(days_from_civil(2023, 12, 5) * 86_400 + 22 * 3600 + 13 * 60 + 20)
        );
        assert_eq!(parse_x509_time(0x17, "700101000000+0100"), None);
        assert_eq!(parse_x509_time(0x17, "701301000000Z"), None);
        // Nonexistent calendar days must not roll into the next month.
        assert_eq!(parse_x509_time(0x18, "20230231000000Z"), None);
        assert_eq!(parse_x509_time(0x18, "20230431000000Z"), None);
        assert_eq!(parse_x509_time(0x18, "20230229000000Z"), None);
        assert_eq!(parse_x509_time(0x18, "19000229000000Z"), None);
        assert!(parse_x509_time(0x18, "20240229000000Z").is_some());
        assert!(parse_x509_time(0x18, "20000229000000Z").is_some());
    }
}
