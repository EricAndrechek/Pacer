//! Numbers and times as people are told them.

use pacer_domain::UtcMs;

use crate::{DAY_MS, HOUR_MS, MINUTE_MS};

/// `75`: no limit is known any better.
pub fn whole(percent: f64) -> String {
    format!("{:.0}", percent.round())
}

/// Three figures of it: `$12.3`, `$10.8k`.
pub fn cost(usd: f64) -> String {
    match usd {
        ..0.005 => "$0".to_owned(),
        ..10.0 => format!("${usd:.2}"),
        ..100.0 => format!("${usd:.1}"),
        ..1e3 => format!("${usd:.0}"),
        ..1e5 => format!("${:.1}k", usd / 1e3),
        ..1e6 => format!("${:.0}k", usd / 1e3),
        ..1e8 => format!("${:.1}M", usd / 1e6),
        _ => format!("${:.0}M", usd / 1e6),
    }
}

/// `$1,234.56`.
pub fn cost_exact(usd: f64) -> String {
    let text = format!("{usd:.2}");
    let (whole, cents) = text.split_once('.').unwrap_or((&text, "00"));
    let mut grouped = String::new();
    for (nth, digit) in whole.chars().enumerate() {
        if nth > 0 && (whole.len() - nth).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    format!("${grouped}.{cents}")
}

/// `999`, `12.3K`, `1.2M`.
pub fn tokens(count: f64) -> String {
    match count {
        ..1e3 => format!("{:.0}", count.floor()),
        ..1e5 => format!("{:.1}K", count / 1e3),
        ..1e6 => format!("{:.0}K", count / 1e3),
        ..1e8 => format!("{:.1}M", count / 1e6),
        ..1e9 => format!("{:.0}M", count / 1e6),
        _ => format!("{:.1}B", count / 1e9),
    }
}

/// How long ago, for something that nobody looked at for a while.
pub fn ago(ms: i64) -> String {
    let minutes = nearest(ms, MINUTE_MS).max(1);
    let hours = nearest(ms, HOUR_MS);
    match (minutes, hours) {
        (..60, _) => format!("{minutes} min ago"),
        (_, ..48) => format!("{hours} hr ago"),
        _ => format!("{} days ago", nearest(ms, DAY_MS)),
    }
}

/// `in 5 hours`, from `now` on.
pub fn until(at: UtcMs, now: UtcMs) -> String {
    let left = (at.0 - now.0).max(0);
    let (minutes, hours) = (nearest(left, MINUTE_MS).max(1), nearest(left, HOUR_MS));
    let (count, unit) = match (minutes, hours) {
        (..60, _) => (minutes, "minute"),
        (_, ..24) => (hours, "hour"),
        _ => (nearest(left, DAY_MS), "day"),
    };
    format!("in {count} {unit}{}", if count == 1 { "" } else { "s" })
}

fn nearest(ms: i64, unit: i64) -> i64 {
    (ms + unit / 2).div_euclid(unit)
}

/// `Acme` for `acme`.
pub fn name(word: &str) -> String {
    let mut letters = word.chars();
    let first = letters.next().map(|letter| letter.to_uppercase());
    first.into_iter().flatten().chain(letters).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: i64 = 1000;

    #[test]
    fn amounts_have_three_figures() {
        for (usd, text) in [
            (0.0, "$0"),
            (0.42, "$0.42"),
            (12.34, "$12.3"),
            (123.4, "$123"),
            (10_770.42, "$10.8k"),
            (123_456.0, "$123k"),
            (1_234_567.0, "$1.2M"),
        ] {
            assert_eq!(cost(usd), text);
        }
        for (usd, text) in [
            (0.42, "$0.42"),
            (123.0, "$123.00"),
            (10_770.42, "$10,770.42"),
            (1_234_567.891, "$1,234,567.89"),
        ] {
            assert_eq!(cost_exact(usd), text);
        }
        for (count, text) in [
            (999.0, "999"),
            (12_300.0, "12.3K"),
            (123_000.0, "123K"),
            (1_200_000.0, "1.2M"),
            (250_000_000.0, "250M"),
            (2_500_000_000.0, "2.5B"),
        ] {
            assert_eq!(tokens(count), text);
        }
    }

    #[test]
    fn an_age_is_in_the_unit_that_says_it() {
        for (ms, text) in [
            (10 * SECOND, "1 min ago"),
            (29 * SECOND, "1 min ago"),
            (59 * MINUTE_MS, "59 min ago"),
            (59 * MINUTE_MS + 29 * SECOND, "59 min ago"),
            (59 * MINUTE_MS + 30 * SECOND, "1 hr ago"),
            (3599 * SECOND, "1 hr ago"),
            (HOUR_MS, "1 hr ago"),
            (90 * MINUTE_MS, "2 hr ago"),
            (47 * HOUR_MS + 1799 * SECOND, "47 hr ago"),
            (47 * HOUR_MS + 1800 * SECOND, "2 days ago"),
            (48 * HOUR_MS, "2 days ago"),
            (3 * DAY_MS, "3 days ago"),
        ] {
            assert_eq!(ago(ms), text, "{ms}");
        }
    }

    #[test]
    fn what_comes_is_said_to_the_nearest() {
        for (ms, text) in [
            (0, "in 1 minute"),
            (40 * MINUTE_MS, "in 40 minutes"),
            (HOUR_MS, "in 1 hour"),
            (5 * HOUR_MS - SECOND, "in 5 hours"),
            (DAY_MS - SECOND, "in 1 day"),
            (7 * DAY_MS - HOUR_MS, "in 7 days"),
        ] {
            assert_eq!(until(UtcMs(5 + ms), UtcMs(5)), text);
        }
    }
}
