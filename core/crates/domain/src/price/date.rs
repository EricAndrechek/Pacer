use crate::{Day, UtcMs};

/// The two ways the price file writes a moment: `2026-12-01`, which is midnight
/// UTC, and `2026-12-01T01:09:58Z` (or with an offset such as `+02:00`).
pub(super) fn moment(text: &str) -> Option<UtcMs> {
    let Some((day, time)) = text.split_once('T') else {
        return day_start(text);
    };
    let (clock, east) = match time.strip_suffix('Z') {
        Some(clock) => (clock, 0),
        None => {
            let (clock, offset) = time.split_at_checked(time.rfind(['+', '-'])?)?;
            let minutes = hours_and_minutes(offset.get(1..)?)?;
            (
                clock,
                if offset.starts_with('-') {
                    -minutes
                } else {
                    minutes
                },
            )
        }
    };
    let (clock, fraction) = clock.split_once('.').unwrap_or((clock, "0"));
    let (hours_minutes, seconds) = clock.rsplit_once(':')?;
    let seconds = below(seconds, 60)?;
    // Milliseconds are what Pacer keeps; the rest is dropped.
    let millis: String = fraction.chars().chain("00".chars()).take(3).collect();
    let millis = below(&millis, 1000)?;
    let minutes = hours_and_minutes(hours_minutes)? - east;
    Some(UtcMs(
        day_start(day)?.0 + (minutes * 60 + seconds) * 1000 + millis,
    ))
}

/// `2026-12-01`. Days counted from a date by Howard Hinnant's `days_from_civil`.
fn day_start(text: &str) -> Option<UtcMs> {
    if text.len() != 10 {
        return None;
    }
    let mut parts = text.split('-').map(|part| part.parse::<i64>().ok());
    let (year, month, day) = (parts.next()??, parts.next()??, parts.next()??);
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let day = Day(era * 146_097 + day_of_era - 719_468);
    // Written back it must be the same text, which refuses the 31st of February
    // and every other spelling at once.
    (day.to_string() == text).then_some(UtcMs(day.0 * 86_400_000))
}

fn hours_and_minutes(text: &str) -> Option<i64> {
    let (hours, minutes) = text.split_once(':')?;
    Some(below(hours, 24)? * 60 + below(minutes, 60)?)
}

fn below(text: &str, limit: i64) -> Option<i64> {
    let plain = text.len() >= 2 && text.bytes().all(|byte| byte.is_ascii_digit());
    text.parse().ok().filter(|n| plain && *n < limit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_spellings_are_utc() {
        for (text, ms) in [
            ("2026-06-30", 1_782_777_600_000),
            ("1970-01-01", 0),
            ("2024-02-29", 1_709_164_800_000),
            ("2026-11-26T13:49:43Z", 1_795_700_983_000),
            ("2026-11-26T13:49:43.5Z", 1_795_700_983_500),
            ("2026-11-26T13:49:43.123456Z", 1_795_700_983_123),
            ("2026-11-26T15:49:43+02:00", 1_795_700_983_000),
            ("2026-11-26T08:19:43-05:30", 1_795_700_983_000),
        ] {
            assert_eq!(moment(text), Some(UtcMs(ms)), "{text}");
        }
    }

    #[test]
    fn anything_else_is_refused() {
        for text in [
            "",
            "not a date",
            "2026-02-30",
            "2026-13-01",
            "2026-1-1",
            "2026-11-26T",
            "2026-11-26T13:49Z",
            "2026-11-26T13:49:43",
            "2026-11-26T24:00:00Z",
            "2026-11-26T13:49:60Z",
            "2026-11-26T1:49:43Z",
            "2026-11-26 13:49:43Z",
            "99999999999999-01-01",
        ] {
            assert_eq!(moment(text), None, "{text}");
        }
    }
}
