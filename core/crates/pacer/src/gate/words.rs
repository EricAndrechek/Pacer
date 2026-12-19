//! Numbers and times as the gate writes them. People read them, and so do scripts:
//! another rounding is another answer.

use pacer_domain::{Day, UtcMs, Zone};

const DAY: i64 = 86_400;
const WEEKDAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// `95`, `41.5`, `33.3333`: six digits that count, as C's `%.6g`.
pub fn number(value: f64) -> String {
    if value == value.round() && value.abs() < 1e15 {
        return format!("{value:.0}");
    }
    let whole = value.abs().log10().floor();
    let places = (5.0 - whole).clamp(0.0, 17.0) as usize;
    trimmed(&format!("{value:.places$}")).to_owned()
}

/// As short as says it exactly: `42`, `4.9382716049`.
pub fn exact(value: f64) -> String {
    format!("{value}")
}

/// `+3`, `-12`, `+0`.
pub fn signed(value: f64) -> String {
    format!("{value:+.0}")
}

/// `62`, `4.5`.
pub fn percent(value: f64) -> String {
    trimmed(&format!("{value:.1}")).to_owned()
}

fn trimmed(text: &str) -> &str {
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.')
    } else {
        text
    }
}

/// `3d 9h`, `1h 12m`, `7m`, or `?` for nothing.
pub fn human(seconds: impl Into<Option<i64>>) -> String {
    let Some(seconds) = seconds.into() else {
        return "?".to_owned();
    };
    let (days, hours) = (seconds / DAY, seconds % DAY / 3600);
    let minutes = seconds % 3600 / 60;
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else {
        format!("{minutes}m")
    }
}

/// Of a limit that reset after it was last read. Nothing was read since, so what it was then
/// is all anybody knows, and no number to show beside "has room".
pub fn used_before(used: f64, resets_in: Option<i64>) -> String {
    let ago = match resets_in.map(|seconds| -seconds) {
        Some(ago) if ago >= 60 => format!("{} ago", human(ago)),
        _ => "just now".to_owned(),
    };
    format!("reset {ago}, was {}%", percent(used))
}

/// The local clock, at one moment.
#[derive(Debug, Clone, Copy)]
pub struct Clock<'a> {
    pub zone: &'a Zone,
    pub now: UtcMs,
}

impl Clock<'_> {
    /// `Sun 5:00 PM`, so many seconds from now.
    pub fn after(&self, seconds: impl Into<Option<i64>>) -> String {
        seconds.into().map_or_else(
            || "?".to_owned(),
            |seconds| self.weekday_and_time(self.moment_after(seconds)),
        )
    }

    /// The same for a moment, with its date once the weekday could be another week's.
    pub fn at(&self, at: UtcMs) -> String {
        let ahead = at.0 - self.now.0;
        if -DAY * 1000 < ahead && ahead < 6 * DAY * 1000 {
            return self.weekday_and_time(at);
        }
        let day = self.zone.day_of(at);
        let date = day.to_string();
        let part = |range| {
            date.get(range)
                .and_then(|text: &str| text.parse::<usize>().ok())
        };
        let month = part(5..7).and_then(|month| MONTHS.get(month.wrapping_sub(1)));
        let date = part(8..10).unwrap_or_default();
        let (weekday, month) = (weekday(day), month.unwrap_or(&""));
        format!("{weekday} {month} {date} {}", self.time(at))
    }

    /// When something is free again: `Sat`, or within a day `5:00 PM`.
    pub fn until(&self, seconds: i64) -> String {
        let at = self.moment_after(seconds);
        if seconds < DAY {
            self.time(at)
        } else {
            weekday(self.zone.day_of(at)).to_owned()
        }
    }

    /// Limits reset on the minute. What is left until then is told in whole seconds, and
    /// servers are not exact to the second: cut to the minute it would be the one before.
    fn moment_after(&self, seconds: i64) -> UtcMs {
        const INEXACT_MS: i64 = 2_000;
        let after = seconds.saturating_mul(1000).saturating_add(INEXACT_MS);
        UtcMs(self.now.0.saturating_add(after))
    }

    fn weekday_and_time(&self, at: UtcMs) -> String {
        format!("{} {}", weekday(self.zone.day_of(at)), self.time(at))
    }

    fn time(&self, at: UtcMs) -> String {
        let minutes = self.zone.minute_of_day(at);
        let half = if minutes < 12 * 60 { "AM" } else { "PM" };
        let hour = (minutes / 60 + 11) % 12 + 1;
        format!("{hour}:{:02} {half}", minutes % 60)
    }
}

fn weekday(day: Day) -> &'static str {
    WEEKDAYS[day.0.rem_euclid(7) as usize]
}

/// `22:41Z`. In UTC, as a verdict is read by whoever it concerns.
pub fn utc_clock(at: UtcMs) -> String {
    let minutes = Zone::utc().minute_of_day(at);
    format!("{:02}:{:02}Z", minutes / 60, minutes % 60)
}

/// `2026-12-18T09:00:00Z`.
pub fn stamp(at: UtcMs) -> String {
    let seconds = at.0.div_euclid(1000).rem_euclid(DAY);
    let (hour, minute, second) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    let day = Zone::utc().day_of(at);
    format!("{day}T{hour:02}:{minute:02}:{second:02}Z")
}

/// A [`stamp`] read back, and what other programs write for one: with parts of a
/// second, or with an offset.
pub fn moment(text: &str) -> Option<UtcMs> {
    let number = |range: std::ops::Range<usize>| -> Option<i64> {
        let digits = text.get(range)?;
        digits.bytes().all(|b| b.is_ascii_digit()).then_some(())?;
        digits.parse().ok()
    };
    let marks = [(4, b'-'), (7, b'-'), (10, b'T'), (13, b':'), (16, b':')];
    let bytes = text.as_bytes();
    if marks.iter().any(|(at, mark)| bytes.get(*at) != Some(mark)) {
        return None;
    }
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
    if !(1..=12).contains(&month) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    // Days before the month, from a March that starts the year, so that a leap day
    // comes last (Howard Hinnant's `days_from_civil`).
    let shifted = year - i64::from(month <= 2);
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let of_era = shifted.rem_euclid(400) * 365 + shifted.rem_euclid(400) / 4
        - shifted.rem_euclid(400) / 100
        + of_year;
    let days = shifted.div_euclid(400) * 146_097 + of_era - 719_468;
    if Day(days).to_string() != text.get(0..10)? {
        return None;
    }

    let mut rest = text.get(19..)?;
    let mut ms = 0;
    if let Some(fraction) = rest.strip_prefix('.') {
        let digits = fraction.bytes().take_while(u8::is_ascii_digit).count();
        ms = (fraction.get(..digits)?.parse::<f64>().ok()? / 10f64.powi(digits as i32) * 1000.0)
            as i64;
        rest = &fraction[digits..];
    }
    let east = match rest.as_bytes() {
        b"Z" => 0,
        [sign @ (b'+' | b'-'), _, _, b':', _, _] => {
            let part = |range| {
                rest.get(range)
                    .and_then(|text: &str| text.parse::<i64>().ok())
            };
            let minutes = part(1..3)? * 60 + part(4..6)?;
            if *sign == b'-' { -minutes } else { minutes }
        }
        _ => return None,
    };
    let seconds = days * DAY + hour * 3600 + (minute - east) * 60 + second;
    Some(UtcMs(seconds * 1000 + ms))
}

/// The first eight letters tell logins apart, as `pacer accounts` prints them.
pub fn short(account: &str) -> &str {
    if account.is_empty() {
        return "unnamed";
    }
    let end = account.char_indices().nth(8);
    end.map_or(account, |(end, _)| &account[..end])
}

pub fn shorts<'a>(accounts: impl IntoIterator<Item = &'a String>) -> String {
    let shorts: Vec<_> = accounts.into_iter().map(|account| short(account)).collect();
    shorts.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: UtcMs = UtcMs(1_768_381_200_000); // Wednesday, 2026-01-14 09:00 UTC

    #[test]
    fn numbers_have_six_digits_that_count() {
        let written = [95.0, 41.5, 33.333_333, 0.25, 99.999_999, -3.0].map(number);
        assert_eq!(written, ["95", "41.5", "33.3333", "0.25", "100", "-3"]);
        assert_eq!([61.999_99, 4.5, 0.0].map(percent), ["62", "4.5", "0"]);
    }

    #[test]
    fn times_are_told_as_far_as_they_are_off() {
        let clock = Clock {
            zone: &Zone::utc(),
            now: NOW,
        };
        assert_eq!(clock.after(6000), "Wed 10:40 AM");
        assert_eq!(clock.after(None), "?");
        // 500 ms after nine, and it resets at five to ten: 3,299.5 seconds.
        let later = Clock {
            now: UtcMs(NOW.0 + 500),
            ..clock
        };
        assert_eq!(later.after(3299), "Wed 9:55 AM");
        assert_eq!(later.until(3299), "9:55 AM");
        assert_eq!(clock.at(UtcMs(NOW.0 + 3 * 3_600_000)), "Wed 12:00 PM");
        assert_eq!(
            clock.at(UtcMs(NOW.0 + 20 * DAY * 1000)),
            "Tue Feb 3 9:00 AM"
        );
        assert_eq!(clock.until(320_000), "Sun");
        assert_eq!(clock.until(15 * 3600), "12:00 AM");
        assert_eq!(human(320_000), "3d 16h");
        assert_eq!(human(4000), "1h 6m");
        assert_eq!(human(59), "0m");
    }

    #[test]
    fn a_stamp_is_read_back() {
        assert_eq!(stamp(NOW), "2026-01-14T09:00:00Z");
        assert_eq!(utc_clock(NOW), "09:00Z");
        for (text, ms) in [
            ("2026-01-14T09:00:00Z", 0),
            ("2026-01-14T09:00:00.250Z", 250),
            ("2026-01-14T10:30:00+01:30", 0),
            ("2026-01-14T04:00:00-05:00", 0),
        ] {
            assert_eq!(moment(text), Some(UtcMs(NOW.0 + ms)), "{text}");
        }
        let leap = moment("2024-02-29T00:00:00Z").unwrap();
        assert_eq!(stamp(leap), "2024-02-29T00:00:00Z");
        for wrong in [
            "",
            "yesterday",
            "2026-02-30T00:00:00Z",
            "2026-01-14T09:00:00",
            "2026-01-14",
            "2026-13-14T09:00:00Z",
        ] {
            assert_eq!(moment(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn a_login_nobody_named_is_called_so() {
        assert_eq!(short("acme0001-main"), "acme0001");
        assert_eq!(short("acme"), "acme");
        assert_eq!(short(""), "unnamed");
    }
}
