//! In words: what is in no answer because it could not be read.

use pacer_domain::{UtcMs, Zone};
use pacer_engine::missing::{Lines, Unknown, What};

use crate::usage::grouped;

/// Where to say that Pacer does not know something.
pub const ISSUES: &str = "https://github.com/EricAndrechek/Pacer/issues";

/// More names than this in a sentence say no more.
const NAMED: usize = 3;

/// What an agent says and this Pacer does not know. `name` is what people call the agent.
pub fn unknown(of: &Unknown, name: &str, zone: &Zone) -> String {
    let writer = match &of.clients[..] {
        [] => name.to_owned(),
        [only] => format!("{name} {only}"),
        [first, .., last] => format!("{name} {first} to {last}"),
    };
    let days = days(&of.lines, zone);
    match &of.what {
        What::Lines {
            nothing_since: Some(since),
        } => format!(
            "{writer} writes its usage in a way that this Pacer does not know, so nothing since \
             {} is counted.",
            zone.day_of(*since)
        ),
        What::Lines { .. } => {
            let (lines, are) = counted(of.lines.lines);
            format!(
                "{lines} of {writer} {are} of a kind that this Pacer does not know, {days}, so \
                 what was used there is missing."
            )
        }
        What::Tokens(names) => format!(
            "{writer} reports something that this Pacer does not count ({}), {days}, so more was \
             used than is shown.",
            some(names)
        ),
        What::Numbers(names) => format!(
            "{writer} reports numbers that this Pacer does not know ({}), {days}. By their names \
             they are no tokens, so nothing is missing.",
            some(names)
        ),
    }
}

/// What follows when nothing of it can be read again. What comes next can.
pub fn gone(of: &Unknown) -> String {
    let stays = "It cannot be read again, so it stays so.";
    if !of.goes_on {
        return stays.to_owned();
    }
    format!(
        "{stays} A newer Pacer may read what comes next. If this one is the newest, please tell \
         us: {ISSUES}"
    )
}

fn some(names: &[String]) -> String {
    let mut some: Vec<_> = names.iter().take(NAMED).map(String::as_str).collect();
    some.extend((names.len() > NAMED).then_some("more"));
    some.join(", ")
}

/// How many lines, and whether they "is" or "are".
pub fn counted(lines: u64) -> (String, &'static str) {
    match lines {
        1 => ("One line".to_owned(), "is"),
        more => (format!("{} lines", grouped(more)), "are"),
    }
}

pub fn days(lines: &Lines, zone: &Zone) -> String {
    let day = |at: UtcMs| zone.day_of(at);
    match (day(lines.since), day(lines.until)) {
        (first, last) if first == last => format!("on {first}"),
        (first, last) => format!("from {first} to {last}"),
    }
}

#[cfg(test)]
mod tests {
    use pacer_domain::ProviderId;

    use super::*;

    const NOON: i64 = 1_797_595_200_000;
    const DAY: i64 = 24 * 60 * 60 * 1000;

    fn said(what: What, lines: u64, since: i64, clients: &[&str]) -> String {
        let of = Unknown {
            agent: ProviderId::new("agent-a"),
            what,
            lines: Lines {
                lines,
                since: UtcMs(NOON - since * DAY),
                until: UtcMs(NOON),
            },
            clients: clients.iter().map(|&client| client.to_owned()).collect(),
            gone: false,
            goes_on: true,
        };
        unknown(&of, "Agent A", &Zone::utc())
    }

    #[test]
    fn it_says_who_and_when_and_what_follows() {
        let lines = |nothing_since| What::Lines { nothing_since };
        assert_eq!(
            said(lines(None), 1, 0, &["2.1.10"]),
            "One line of Agent A 2.1.10 is of a kind that this Pacer does not know, on \
             2026-12-18, so what was used there is missing."
        );
        assert_eq!(
            said(lines(None), 1_200, 3, &["2.1.9", "2.1.10", "3.0.0"]),
            "1,200 lines of Agent A 2.1.9 to 3.0.0 are of a kind that this Pacer does not know, \
             from 2026-12-15 to 2026-12-18, so what was used there is missing."
        );
        assert_eq!(
            said(lines(Some(UtcMs(NOON - DAY))), 1_200, 3, &["3.0.0"]),
            "Agent A 3.0.0 writes its usage in a way that this Pacer does not know, so nothing \
             since 2026-12-17 is counted."
        );
        let names = ["a", "b", "c", "d"].map(str::to_owned);
        assert_eq!(
            said(What::Tokens(names.clone().into()), 1, 0, &[]),
            "Agent A reports something that this Pacer does not count (a, b, c, more), on \
             2026-12-18, so more was used than is shown."
        );
        assert_eq!(
            said(What::Numbers(names[..1].into()), 1, 0, &["2.1.10"]),
            "Agent A 2.1.10 reports numbers that this Pacer does not know (a), on 2026-12-18. By \
             their names they are no tokens, so nothing is missing."
        );
    }
}
