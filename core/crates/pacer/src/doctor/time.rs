//! The clock and the time zone: what happened is sorted into days by them.

use std::env;

use pacer_domain::UtcMs;

use super::Check;
use crate::setup::Claude;
use crate::usage::zone;

const ABOUT: &str = "time";

/// Pacer is younger than this, so a clock before it was never set: 2026-01-01.
const FIRST: UtcMs = UtcMs(1_767_225_600_000);
/// What two clocks may differ by.
const APART_MS: i64 = 2 * 60_000;

pub fn look(claude: &Claude, now: UtcMs, checks: &mut Vec<Check>) {
    let last = claude.used.iter().map(|used| used.at).max();
    if now < FIRST || last.is_some_and(|last| last.0 > now.0 + APART_MS) {
        checks.push(
            Check::todo(
                ABOUT,
                "The clock is behind: Claude Code's last answer is from later than now.",
            )
            .run("timedatectl"),
        );
    }
    let east = minutes_east(now);
    let named = env::var("TZ").ok().filter(|name| !name.is_empty());
    checks.push(match named {
        Some(named) if east == 0 && !is_zero(&named) => Check::todo(
            ABOUT,
            "TZ names a time zone that this system does not know, so days are counted in UTC. \
             Install its time zones: the package is called tzdata.",
        ),
        _ if east == 0 => Check::note(
            ABOUT,
            "Days are counted in UTC. If yours is another time zone, set it in the system or in \
             TZ.",
        ),
        _ => Check::ok(ABOUT, format!("Days are counted in UTC{}.", offset(east))),
    });
}

/// This computer's offset as the day began.
fn minutes_east(now: UtcMs) -> i64 {
    let zone = zone(now);
    let today = zone.day_of(now);
    let midnight = UtcMs(today.0 * 24 * 60 * 60_000);
    (midnight.0 - zone.slots_of(today).from.start().0) / 60_000
}

/// Zones without an offset, now or always, are few and known.
fn is_zero(name: &str) -> bool {
    let name = name.trim_start_matches(':');
    let zero = [
        "UTC",
        "GMT",
        "UCT",
        "Zulu",
        "Universal",
        "Greenwich",
        "WET",
        "London",
        "Lisbon",
        "Dublin",
        "Belfast",
        "Jersey",
        "Guernsey",
        "Madeira",
        "Canary",
        "Faroe",
        "Faeroe",
        "Reykjavik",
        "Iceland",
        "Africa/",
        "Atlantic/",
        "America/Danmarkshavn",
        "GB",
        "Eire",
        "Portugal",
        "Antarctica/Troll",
    ];
    zero.iter().any(|zero| name.contains(zero)) || name.ends_with("localtime")
}

fn offset(east: i64) -> String {
    let sign = if east < 0 { '-' } else { '+' };
    let east = east.abs();
    format!("{sign}{:02}:{:02}", east / 60, east % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_are_written_as_everyone_does() {
        assert_eq!(offset(330), "+05:30");
        assert_eq!(offset(-300), "-05:00");
        assert!(is_zero("UTC0") && is_zero("Europe/London") && !is_zero("Europe/Berlin"));
    }
}
