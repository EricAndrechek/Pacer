//! The one date format transcripts use: RFC 3339.

use pacer_domain::UtcMs;

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// `2026-03-01T12:00:00.123Z`, with or without the fraction, and with an offset in
/// place of the `Z`. Digits beyond the millisecond are dropped. `None` for
/// anything else, a date that does not exist included.
pub fn parse(text: &str) -> Option<UtcMs> {
    let text = text.as_bytes();
    let (moment, rest) = text.split_at_checked(19)?;
    let separators = [(4, b'-'), (7, b'-'), (10, b'T'), (13, b':'), (16, b':')];
    if separators.iter().any(|(at, byte)| moment[*at] != *byte) {
        return None;
    }
    let part = |from: usize, to: usize| number(&moment[from..to]);
    let (year, month, day) = (part(0, 4)?, part(5, 7)?, part(8, 10)?);
    let (hour, minute, second) = (part(11, 13)?, part(14, 16)?, part(17, 19)?);
    if !(1..=12).contains(&month) || day < 1 || day > days_in(year, month) {
        return None;
    }
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }

    let (millis, zone) = match rest.strip_prefix(b".") {
        None => (0, rest),
        Some(rest) => {
            let digits = rest.iter().take_while(|byte| byte.is_ascii_digit()).count();
            let (fraction, zone) = rest.split_at(digits);
            let shown = number(&fraction[..digits.min(3)])?;
            (shown * [100, 10, 1][digits.min(3) - 1], zone)
        }
    };
    let offset = match zone {
        b"Z" => 0,
        [sign @ (b'+' | b'-'), h1, h2, b':', m1, m2] => {
            let (hours, minutes) = (number(&[*h1, *h2])?, number(&[*m1, *m2])?);
            let offset = (hours * 60 + minutes) * 60_000;
            if *sign == b'-' { -offset } else { offset }
        }
        _ => return None,
    };
    let time = ((hour * 60 + minute) * 60 + second) * 1000 + millis;
    Some(UtcMs(
        days_before(year, month, day) * DAY_MS + time - offset,
    ))
}

/// `None` unless it is all digits, and at least one.
fn number(digits: &[u8]) -> Option<i64> {
    if digits.is_empty() {
        return None;
    }
    digits.iter().try_fold(0, |number, digit| {
        digit
            .is_ascii_digit()
            .then(|| number * 10 + i64::from(digit - b'0'))
    })
}

fn days_in(year: i64, month: i64) -> i64 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days from 1970-01-01 to a date (Howard Hinnant's `days_from_civil`).
fn days_before(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let month = if month > 2 { month - 3 } else { month + 9 };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let day_of_year = (153 * month + 2) / 5 + day - 1;
    era * 146_097 + year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_shapes_transcripts_have_had() {
        for (text, expected) in [
            ("1970-01-01T00:00:00.000Z", 0),
            ("2026-05-06T20:00:00.123Z", 1_778_097_600_123),
            ("2026-05-06T20:00:00Z", 1_778_097_600_000),
            ("2026-05-06T20:00:00.1Z", 1_778_097_600_100),
            ("2026-05-06T20:00:00.123999Z", 1_778_097_600_123),
            ("2026-05-06T22:00:00.123+02:00", 1_778_097_600_123),
            ("2026-05-06T14:30:00-05:30", 1_778_097_600_000),
            ("2024-02-29T00:00:00Z", 1_709_164_800_000),
            ("2000-02-29T23:59:59.999Z", 951_868_799_999),
        ] {
            assert_eq!(parse(text), Some(UtcMs(expected)), "{text}");
        }
    }

    #[test]
    fn refuses_what_is_no_moment() {
        for text in [
            "",
            "yesterday",
            "2026-05-06",
            "2026-05-06 20:00:00Z",
            "2026-05-06T20:00:00",
            "2026-05-06T20:00:00.Z",
            "2026-02-29T00:00:00Z",
            "2026-13-01T00:00:00Z",
            "2026-05-06T24:00:00Z",
            "2026-05-06T20:00:00Zz",
            "2026-05-06T20:00:0é",
            "+026-05-06T20:00:00Z",
        ] {
            assert_eq!(parse(text), None, "{text}");
        }
    }

    #[test]
    fn every_day_follows_the_one_before() {
        let mut before = days_before(1969, 12, 31);
        for year in 1970..2200 {
            for month in 1..=12 {
                for day in 1..=days_in(year, month) {
                    assert_eq!(days_before(year, month, day), before + 1);
                    before += 1;
                }
            }
        }
    }
}
