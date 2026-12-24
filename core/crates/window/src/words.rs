// SPDX-License-Identifier: MIT
//! How numbers, times and money are written: the Mac app's formats (`PacerUI`'s
//! `pacerCost`, `pacerTokens`, `pacerResetCaption`, `PacerReadAge`), so that the same number
//! reads the same on every Pacer.

use pacer_domain::{Day, UtcMs};

const MINUTE: i64 = 60;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

/// Where this computer's clock stands against UTC, at a moment. A trait, so that tests can
/// say it.
pub trait Local {
    fn minutes_east(&self, at: UtcMs) -> i64;
}

/// A clock that is always so many minutes east of UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fixed(pub i64);

impl Local for Fixed {
    fn minutes_east(&self, _: UtcMs) -> i64 {
        self.0
    }
}

/// The moment, the clock it is read on, and whether its hours go to 12.
pub struct Time<'a> {
    pub now: UtcMs,
    pub zone: &'a dyn Local,
    pub hour12: bool,
}

impl Time<'_> {
    fn local_seconds(&self, at: UtcMs) -> i64 {
        at.0.div_euclid(1000) + self.zone.minutes_east(at) * MINUTE
    }

    /// The day it is at `at` here.
    pub fn day_of(&self, at: UtcMs) -> Day {
        Day(self.local_seconds(at).div_euclid(DAY))
    }

    /// The first moment of `day` here, near enough: at the offset of the moment asked about.
    pub fn start_of(&self, day: Day, near: UtcMs) -> UtcMs {
        let offset = self.zone.minutes_east(near) * MINUTE;
        UtcMs((day.0 * DAY - offset) * 1000)
    }

    /// "9:14 PM", or "21:14".
    pub fn clock(&self, at: UtcMs) -> String {
        let seconds = self.local_seconds(at).rem_euclid(DAY);
        let (hour, minute) = (seconds / HOUR, seconds % HOUR / MINUTE);
        if self.hour12 {
            format!("{}:{minute:02} {}", twelve(hour), half(hour))
        } else {
            format!("{hour}:{minute:02}")
        }
    }

    /// "Mon 3 PM", or "Mon 15:00": a day of the week and its hour, as for a weekly reset.
    pub fn weekday_clock(&self, at: UtcMs) -> String {
        let local = self.local_seconds(at);
        let day = weekday_short(Day(local.div_euclid(DAY)));
        let seconds = local.rem_euclid(DAY);
        let hour = seconds / HOUR;
        if self.hour12 {
            format!("{day} {} {}", twelve(hour), half(hour))
        } else {
            format!("{day} {hour}:{:02}", seconds % HOUR / MINUTE)
        }
    }

    /// An hour of a chart's axis: "3p", "12a", or "15".
    pub fn hour_tick(&self, at: UtcMs) -> String {
        let hour = self.local_seconds(at).rem_euclid(DAY) / HOUR;
        if self.hour12 {
            format!("{}{}", twelve(hour), if hour < 12 { "a" } else { "p" })
        } else {
            hour.to_string()
        }
    }
}

fn twelve(hour: i64) -> i64 {
    match hour % 12 {
        0 => 12,
        other => other,
    }
}

fn half(hour: i64) -> &'static str {
    if hour < 12 { "AM" } else { "PM" }
}

/// Whether a locale's clock has twelve hours, from what `LC_ALL`, `LC_TIME` or `LANG` says, as
/// a Mac decides it from the region.
pub fn hour12_in(locale: &str) -> bool {
    let region = locale.split(['.', '@']).next().unwrap_or_default();
    [
        "en_US", "en_CA", "en_AU", "en_NZ", "en_PH", "en_IN", "es_US", "es_MX", "ar_SA", "hi_IN",
    ]
    .contains(&region)
}

const WEEKDAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

/// "Thursday". 1970-01-01 was one.
pub fn weekday(day: Day) -> &'static str {
    WEEKDAYS[(day.0 + 3).rem_euclid(7) as usize]
}

/// "Jun 10": a day of the month, as the Mac's account header has it in English.
pub fn day_month(day: Day) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    // Written `YYYY-MM-DD`, which is the only way to read a day's parts.
    let text = day.to_string();
    let month = text.get(5..7).and_then(|part| part.parse::<usize>().ok());
    let of_month = text.get(8..10).and_then(|part| part.parse::<u32>().ok());
    match (
        month.and_then(|month| MONTHS.get(month.wrapping_sub(1))),
        of_month,
    ) {
        (Some(month), Some(of_month)) => format!("{month} {of_month}"),
        _ => text,
    }
}

pub fn weekday_short(day: Day) -> &'static str {
    &weekday(day)[..3]
}

/// "in 2 hr.", "in 45 min.", "in 4 days": the largest whole unit, as a Mac's
/// `RelativeDateTimeFormatter` writes it in its short style. "now" within five seconds.
pub fn relative(seconds: i64) -> String {
    if seconds.abs() <= 5 {
        return "now".to_owned();
    }
    let (count, unit) = largest(seconds.abs());
    if seconds > 0 {
        format!("in {count} {unit}")
    } else {
        format!("{count} {unit} ago")
    }
}

fn largest(seconds: i64) -> (i64, &'static str) {
    match seconds {
        ..MINUTE => (seconds, "sec."),
        MINUTE..HOUR => (seconds / MINUTE, "min."),
        HOUR..DAY => (seconds / HOUR, "hr."),
        _ if seconds < 7 * DAY => {
            let days = seconds / DAY;
            (days, if days == 1 { "day" } else { "days" })
        }
        _ => (seconds / (7 * DAY), "wk."),
    }
}

/// "resets in 2 hr. · 9:14 PM", and "resets in 4 days · Mon 3 PM" for a window longer than a day.
pub fn reset_caption(time: &Time, resets_at: UtcMs, length_ms: Option<i64>) -> String {
    let left = (resets_at.0 - time.now.0).div_euclid(1000);
    let clock = if length_ms.is_some_and(|length| length < DAY * 1000) {
        time.clock(resets_at)
    } else {
        time.weekday_clock(resets_at)
    };
    format!("resets {} · {clock}", relative(left))
}

/// "45 min", "3 hr", "4 days": a reset as the menu's one line says it, rounded.
pub fn roughly(seconds: i64) -> String {
    let seconds = seconds.max(0);
    if seconds < 2 * HOUR {
        let fives = ((seconds as f64 / (5 * MINUTE) as f64).round() as i64).max(1);
        format!("{} min", fives * 5)
    } else if seconds < 48 * HOUR {
        format!("{} hr", (seconds as f64 / HOUR as f64).round() as i64)
    } else {
        format!("{} days", (seconds as f64 / DAY as f64).round() as i64)
    }
}

/// "just now", "3m ago", "2h ago", "4d ago": how old a reading is.
pub fn age(seconds: i64) -> String {
    match seconds.max(0) {
        ..30 => "just now".to_owned(),
        seconds if seconds < HOUR => format!("{}m ago", (seconds / MINUTE).max(1)),
        seconds if seconds < DAY => format!("{}h ago", seconds / HOUR),
        seconds => format!("{}d ago", seconds / DAY),
    }
}

/// "42%": a level, to the whole percent.
pub fn percent(value: f64) -> String {
    format!("{}%", value.round() as i64)
}

/// "$0", "$1.23", "$12.3", "$123", "$1.2k", "$123k", "$1.2M": the Mac's `pacerCost`.
pub fn cost(usd: f64) -> String {
    let sign = if usd < 0.0 { "-" } else { "" };
    let usd = usd.abs();
    let body = if usd < 0.005 {
        "0".to_owned()
    } else if usd < 10.0 {
        format!("{usd:.2}")
    } else if usd < 100.0 {
        format!("{usd:.1}")
    } else if usd < 1000.0 {
        format!("{usd:.0}")
    } else {
        scaled(usd, &["k", "M", "B"], 1000.0)
    };
    format!("{sign}${body}")
}

/// "$10,770.42": the whole amount, for a tooltip.
pub fn cost_exact(usd: f64) -> String {
    let cents = (usd.abs() * 100.0).round() as i64;
    let sign = if usd < 0.0 { "-" } else { "" };
    format!("{sign}${}.{:02}", grouped(cents / 100), cents % 100)
}

/// "999", "12.3K", "123K", "1.2M": the Mac's `pacerTokens`.
pub fn tokens(count: u64) -> String {
    if count < 1000 {
        return count.to_string();
    }
    scaled(count as f64, &["K", "M", "B", "T"], 1000.0)
}

/// "4,988".
pub fn grouped(whole: i64) -> String {
    let digits = whole.abs().to_string();
    let mut out = String::new();
    for (nth, digit) in digits.chars().enumerate() {
        if nth > 0 && (digits.len() - nth).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    if whole < 0 { format!("-{out}") } else { out }
}

fn scaled(value: f64, units: &[&str], step: f64) -> String {
    let mut value = value / step;
    let mut unit = 0;
    // Where a rounded value would read "1000k", it is "1.0M".
    while unit + 1 < units.len() && value >= step - 0.05 {
        value /= step;
        unit += 1;
    }
    if value < 99.95 {
        format!("{value:.1}{}", units[unit])
    } else {
        format!("{value:.0}{}", units[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> UtcMs {
        pacer_api::Moment::read(text)
            .map(|it| it.0)
            .unwrap_or(UtcMs(0))
    }

    #[test]
    fn costs_read_as_the_macs_do() {
        assert_eq!(cost(0.001), "$0");
        assert_eq!(cost(0.438833), "$0.44");
        assert_eq!(cost(12.34), "$12.3");
        assert_eq!(cost(123.4), "$123");
        assert_eq!(cost(10_770.42), "$10.8k");
        assert_eq!(cost(123_456.0), "$123k");
        assert_eq!(cost(999_990.0), "$1.0M");
        assert_eq!(cost_exact(10_770.42), "$10,770.42");
        assert_eq!(cost_exact(0.438833), "$0.44");
    }

    #[test]
    fn tokens_read_as_the_macs_do() {
        assert_eq!(tokens(999), "999");
        assert_eq!(tokens(4988), "5.0K");
        assert_eq!(tokens(123_456), "123K");
        assert_eq!(tokens(61_200_345), "61.2M");
        assert_eq!(grouped(4988), "4,988");
        assert_eq!(grouped(1_234_567), "1,234,567");
    }

    #[test]
    fn a_reset_is_said_with_its_clock() {
        let zone = Fixed(-4 * 60);
        let time = Time {
            now: at("2026-10-15T20:00:00Z"),
            zone: &zone,
            hour12: true,
        };
        let session = Some(5 * HOUR * 1000);
        assert_eq!(
            reset_caption(&time, at("2026-10-15T21:00:00Z"), session),
            "resets in 1 hr. · 5:00 PM"
        );
        let week = Some(7 * DAY * 1000);
        assert_eq!(
            reset_caption(&time, at("2026-10-19T15:00:00Z"), week),
            "resets in 3 days · Mon 11 AM"
        );
        let hours24 = Time {
            hour12: false,
            ..time
        };
        assert_eq!(
            hours24.weekday_clock(at("2026-10-19T15:00:00Z")),
            "Mon 11:00"
        );
        assert_eq!(hours24.hour_tick(at("2026-10-15T19:00:00Z")), "15");
        assert_eq!(time.hour_tick(at("2026-10-15T16:00:00Z")), "12p");
        assert_eq!(time.hour_tick(at("2026-10-15T04:00:00Z")), "12a");
    }

    #[test]
    fn time_left_is_its_largest_unit() {
        assert_eq!(relative(3), "now");
        assert_eq!(relative(45), "in 45 sec.");
        assert_eq!(relative(45 * MINUTE + 30), "in 45 min.");
        assert_eq!(relative(2 * HOUR + 59 * MINUTE), "in 2 hr.");
        assert_eq!(relative(DAY + HOUR), "in 1 day");
        assert_eq!(relative(4 * DAY), "in 4 days");
        assert_eq!(roughly(43 * MINUTE), "45 min");
        assert_eq!(roughly(MINUTE), "5 min");
        assert_eq!(roughly(3 * HOUR + 20 * MINUTE), "3 hr");
        assert_eq!(roughly(91 * HOUR), "4 days");
        assert_eq!(age(10), "just now");
        assert_eq!(age(300), "5m ago");
        assert_eq!(age(2 * HOUR + 5), "2h ago");
    }

    #[test]
    fn a_day_of_the_month() {
        assert_eq!(
            day_month(pacer_domain::Day::read("2026-06-10").unwrap()),
            "Jun 10"
        );
        assert_eq!(
            day_month(pacer_domain::Day::read("2026-12-01").unwrap()),
            "Dec 1"
        );
    }

    #[test]
    fn days_and_locales() {
        assert_eq!(weekday(Day(0)), "Thursday");
        assert_eq!(
            pacer_domain::Day::read("2026-10-19").map(weekday),
            Some("Monday")
        );
        assert!(hour12_in("en_US.UTF-8"));
        assert!(!hour12_in("de_DE.UTF-8"));
        assert!(!hour12_in("C.UTF-8"));
        assert_eq!(percent(5.5), "6%");
        assert_eq!(percent(37.0), "37%");
    }
}
