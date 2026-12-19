//! What agents wrote that is in no answer: what this Pacer does not know, and what a crash
//! broke. Only the first is a fault, and one that an update can mend.

use pacer_api::Moment;
use pacer_domain::{UtcMs, Zone};
use pacer_engine::missing::{Lines, Unknown, What, missing};

use super::{Check, Counted};
use crate::missing::{ISSUES, counted, days, gone, unknown};
use crate::open::Pacer;
use crate::usage;

const ABOUT: &str = "transcripts";

/// What broke them can still be going on.
const LATELY_MS: i64 = 7 * 24 * 60 * 60 * 1000;

pub fn look(pacer: &Pacer, now: UtcMs, checks: &mut Vec<Check>) {
    let zone = usage::zone(now);
    match missing(pacer.store.as_ref(), None, now) {
        Ok(missing) => {
            let name = |of: &Unknown| pacer.agent_name(of.agent.as_str()).map(str::to_owned);
            let unknown = missing.unknown.iter();
            checks.extend(unknown.map(|it| {
                let name = name(it).unwrap_or_else(|| it.agent.to_string());
                not_known(it, &name, &zone)
            }));
            checks.extend(missing.broken.map(|lines| broken(&lines, now, &zone)));
        }
        Err(error) => checks.push(Check::unknown(
            ABOUT,
            format!("The store could not be read: {error}."),
        )),
    }
}

fn not_known(of: &Unknown, name: &str, zone: &Zone) -> Check {
    let what = unknown(of, name, zone);
    let code = match of.what {
        What::Lines { .. } => "not_understood",
        What::Tokens(_) => "uncounted",
        What::Numbers(_) => "new_number",
    };
    let check = if !of.is_use() {
        Check::note(ABOUT, what)
    } else if of.gone {
        let text = format!("{what} {}", gone(of));
        match of.goes_on {
            true => Check::todo(ABOUT, text).run("pacer update"),
            false => Check::note(ABOUT, text),
        }
    } else {
        let then =
            format!("A newer Pacer may. If this one is the newest, please tell us: {ISSUES}");
        Check::todo(ABOUT, format!("{what} {then}")).run("pacer update")
    };
    check.of(code, &of.lines)
}

fn broken(lines: &Lines, now: UtcMs, zone: &Zone) -> Check {
    let (many, are) = counted(lines.lines);
    let what = format!(
        "{many} {are} broken, {}: cut off by a crash or a full disk, or written by two at once. \
         Whatever they said is lost.",
        days(lines, zone)
    );
    let is_old = lines.until.0.saturating_add(LATELY_MS) < now.0;
    let check = if is_old {
        Check::note(ABOUT, format!("{what} There is nothing to do."))
    } else {
        let then = "If it becomes more, see whether the disk is full.";
        Check::note(ABOUT, format!("{what} {then}")).run("df -h ~")
    };
    check.of("broken", lines)
}

impl Check {
    fn of(self, what: &'static str, lines: &Lines) -> Self {
        Self {
            counted: Some(Counted {
                what,
                lines: lines.lines,
                since: Moment(lines.since),
                until: Moment(lines.until),
            }),
            ..self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doctor::State::{Note, Todo};

    const NOON: i64 = 1_797_595_200_000;
    const DAY: i64 = 24 * 60 * 60 * 1000;

    fn lines(lines: u64, since: i64, until: i64) -> Lines {
        Lines {
            lines,
            since: UtcMs(NOON - since * DAY),
            until: UtcMs(NOON - until * DAY),
        }
    }

    #[test]
    fn a_crash_is_no_fault_and_says_nothing_to_do_once_it_is_old() {
        let of = |since, until| broken(&lines(379, since, until), UtcMs(NOON), &Zone::utc());
        let old = of(99, 9);
        assert_eq!((old.state, old.run.len()), (Note, 0));
        assert_eq!(
            old.text,
            "379 lines are broken, from 2026-09-10 to 2026-12-09: cut off by a crash or a full \
             disk, or written by two at once. Whatever they said is lost. There is nothing to do."
        );
        let lately = of(99, 1);
        assert_eq!((lately.state, lately.run.len()), (Note, 1));
        let counted = serde_json::to_value(&lately).unwrap()["counted"].clone();
        let expected = serde_json::json!({
            "what": "broken", "lines": 379,
            "since": "2026-09-10T12:00:00Z", "until": "2026-12-17T12:00:00Z",
        });
        assert_eq!(counted, expected);
    }

    #[test]
    fn what_an_update_may_mend_is_to_do() {
        let of = |gone, goes_on| Unknown {
            agent: pacer_domain::ProviderId::new("agent-a"),
            what: What::Tokens(vec!["usage.new_tokens".to_owned()]),
            lines: lines(2, 1, 0),
            clients: vec!["3.0.0".to_owned()],
            gone,
            goes_on,
        };
        let check = |gone, goes_on| not_known(&of(gone, goes_on), "Agent A", &Zone::utc());
        let open = check(false, true);
        assert_eq!(
            (open.state, &open.run[..]),
            (Todo, &["pacer update".to_owned()][..])
        );
        assert!(open.text.ends_with(&format!("please tell us: {ISSUES}")));
        assert_eq!(check(false, false).state, Todo);
        let gone = check(true, false);
        assert_eq!((gone.state, gone.run.len()), (Note, 0));
        let stays = "It cannot be read again, so it stays so.";
        assert!(gone.text.ends_with(stays), "{}", gone.text);
        // What was is lost, and what comes need not be.
        let goes_on = check(true, true);
        assert_eq!((goes_on.state, goes_on.run.len()), (Todo, 1));
        assert!(goes_on.text.contains(stays), "{}", goes_on.text);
    }
}
