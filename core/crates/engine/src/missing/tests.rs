use pacer_domain::SourceId;
use pacer_ports::{Batch, Gap, Gaps, WriterRole};

use super::*;
use crate::testing::{HOUR, Machine, NOON, agent, request};

const DAY: i64 = 24 * HOUR;

fn gap(at: i64, why: Why, client: &str, lines: u64) -> Gap {
    Gap {
        at: UtcMs(at).slot(),
        why,
        client: Some(client.to_owned()).filter(|client| !client.is_empty()),
        lines,
    }
}

/// A machine whose transcript `item` has these.
fn keep(machine: &Machine, item: &str, gone: bool, gaps: Vec<Gap>) {
    let batch = Batch {
        gaps: vec![Gaps {
            provider: agent(),
            source: SourceId::new("transcript"),
            item: item.to_owned(),
            gone,
            gaps,
        }],
        ..Batch::default()
    };
    let mut ledger = machine.store.writer(WriterRole::Command).unwrap();
    ledger.apply(batch, &machine.rules).unwrap();
}

fn uncounted(name: &str) -> Why {
    Why::Uncounted(name.to_owned())
}

fn all(machine: &Machine) -> Missing {
    missing(&machine.store, None, UtcMs(NOON)).unwrap()
}

/// The day of noon, or so many before it.
fn day(before: i64) -> Option<SlotSpan> {
    let zone = Zone::utc();
    Some(zone.slots_of(zone.day_of(UtcMs(NOON - before * DAY))))
}

#[test]
fn a_crash_is_no_word_about_today() {
    let machine = Machine::new();
    assert_eq!(all(&machine), Missing::default());
    let gaps = vec![
        gap(NOON - 9 * DAY, Why::Broken, "", 1),
        gap(NOON - DAY, Why::Broken, "", 2),
    ];
    keep(&machine, "a", false, gaps);
    keep(
        &machine,
        "b",
        false,
        vec![gap(NOON - 2 * HOUR, Why::Unfinished, "", 1)],
    );
    keep(
        &machine,
        "c",
        false,
        vec![gap(NOON - HOUR / 2, Why::Unfinished, "", 1)],
    );
    let found = all(&machine);
    let broken = Lines {
        lines: 4,
        since: UtcMs(NOON - 9 * DAY),
        until: UtcMs(NOON - 2 * HOUR),
    };
    assert_eq!((found.broken, found.unknown), (Some(broken), vec![]));
}

#[test]
fn what_is_new_is_said_of_the_days_it_is_of() {
    let machine = Machine::new();
    let gaps = vec![
        gap(NOON - 3 * DAY, Why::Unknown, "2.1.10", 1),
        gap(NOON - DAY, Why::Unknown, "2.1.9", 2),
        gap(NOON - DAY, uncounted("usage.b_tokens"), "", 5),
        gap(NOON - DAY, uncounted("usage.a_tokens"), "", 5),
    ];
    keep(&machine, "a", false, gaps);
    let of = |span| missing(&machine.store, span, UtcMs(NOON)).unwrap();
    assert_eq!(of(day(0)), Missing::default());
    let unknown = |what, lines, since, until, clients: &[&str]| Unknown {
        agent: agent(),
        what,
        lines: Lines {
            lines,
            since: UtcMs(NOON - since * DAY),
            until: UtcMs(NOON - until * DAY),
        },
        clients: clients.iter().map(|&client| client.to_owned()).collect(),
        gone: false,
        goes_on: true,
    };
    let lines = || What::Lines {
        nothing_since: None,
    };
    let first = unknown(lines(), 1, 3, 3, &["2.1.10"]);
    assert_eq!(of(day(3)).unknown, [first]);
    let names = ["usage.a_tokens", "usage.b_tokens"].map(str::to_owned);
    let all = [
        unknown(lines(), 3, 3, 1, &["2.1.9", "2.1.10"]),
        unknown(What::Tokens(names.into()), 10, 1, 1, &[]),
    ];
    assert_eq!(of(None).unknown, all);
}

/// Every version of an agent may say something more about a request, such as how long it
/// waited. Only of tokens follows that more was used than is shown.
#[test]
fn a_number_that_is_no_token_is_no_use_that_is_missing() {
    let machine = Machine::new();
    let tokens = [
        "novel_cache_tokens",
        "usage.audio_tokens.input",
        "usage.cache_creation",
        "usage.cache_creation.ephemeral_1d",
        "usage.iterations",
        "usage.output_tokens_details",
    ];
    let others = [
        "usage.(not a plain name)",
        "usage.cache_hit_ratio",
        "usage.context_window",
        "usage.queue_ms",
        "usage.server_tool_use.code_runs",
    ];
    let all_names = tokens.iter().chain(&others);
    let gaps = all_names.map(|name| gap(NOON, uncounted(name), "", 1));
    keep(&machine, "a", false, gaps.collect());
    let said: Vec<_> = all(&machine)
        .unknown
        .into_iter()
        .map(|it| (it.lines.lines, it.is_use(), it.what))
        .collect();
    let names = |names: &[&str]| names.iter().map(|&name| name.to_owned()).collect();
    let expected = [
        (6, true, What::Tokens(names(&tokens))),
        (5, false, What::Numbers(names(&others))),
    ];
    assert_eq!(said, expected);
}

#[test]
fn what_is_of_the_last_days_goes_on() {
    let goes_on = |at: i64| {
        let machine = Machine::new();
        keep(&machine, "a", true, vec![gap(at, Why::Unknown, "", 1)]);
        all(&machine).unknown[0].goes_on
    };
    assert!(goes_on(NOON - 6 * DAY) && goes_on(NOON + DAY));
    assert!(!goes_on(NOON - 8 * DAY));
}

#[test]
fn it_is_gone_once_all_of_it_is_deleted() {
    let machine = Machine::new();
    let gaps = || vec![gap(NOON, Why::Unknown, "", 1)];
    keep(&machine, "a", true, gaps());
    assert!(all(&machine).unknown[0].gone);
    keep(&machine, "b", false, gaps());
    assert!(!all(&machine).unknown[0].gone);
}

/// The requests of `count` quarters of an hour from `from` on, one in each.
fn work(machine: &mut Machine, from: i64, count: i64) {
    let requests = (0..count).map(|n| {
        let at = from + n * HOUR / 4;
        request(&format!("r{at}"), at, "model-a", "/w/acme")
    });
    let requests: Vec<_> = requests.collect();
    let source = machine.source(&format!("log of {count}"), &[&requests]);
    machine.agents[0].sources = vec![source];
    machine.catch_up();
}

#[test]
fn a_new_way_to_write_is_said_to_leave_out_everything() {
    let mut machine = Machine::new();
    work(&mut machine, NOON - 3 * DAY, 100);
    let gaps = (0..20).map(|n| gap(NOON - DAY + n * HOUR, Why::Unknown, "3.0.0", 4));
    keep(&machine, "a", false, gaps.collect());
    let nothing_since = |machine: &Machine, span| {
        let found = missing(&machine.store, span, UtcMs(NOON)).unwrap();
        found.unknown.into_iter().find_map(|it| match it.what {
            What::Lines { nothing_since } => nothing_since,
            What::Tokens(_) | What::Numbers(_) => None,
        })
    };
    let began = Some(UtcMs(NOON - DAY));
    for span in [None, day(0), day(1)] {
        assert_eq!(nothing_since(&machine, span), began);
    }
    assert_eq!(nothing_since(&machine, day(2)), None);

    // A session that an older version still has open.
    work(&mut machine, NOON - DAY, 4);
    assert_eq!(nothing_since(&machine, None), began);
    // As much of one as of the other: some of it is counted.
    work(&mut machine, NOON - DAY, 95);
    assert_eq!(nothing_since(&machine, None), None);
    assert_eq!(all(&machine).unknown[0].lines.lines, 80);
}

#[test]
fn since_when_is_found_from_the_end() {
    let slots = |slots: &[(i64, u64)]| -> BTreeMap<_, _> {
        slots
            .iter()
            .map(|(slot, lines)| (Slot(*slot), *lines))
            .collect()
    };
    let since = |unknown: &[(i64, u64)], known: &[(i64, u64)]| {
        since_when(&slots(unknown), &slots(known)).map(|slot| slot.0)
    };
    assert_eq!(since(&[(5, 4), (6, 4), (7, 4)], &[(1, 500)]), Some(5));
    assert_eq!(since(&[(6, 4), (7, 4)], &[]), None, "too few");
    // One odd day, and what came before and after it was read.
    assert_eq!(since(&[(5, 1_000)], &[(1, 50), (6, 50)]), None);
    // An odd line long ago is not where it began.
    assert_eq!(since(&[(1, 1), (9, 50)], &[(1, 80), (2, 80)]), Some(9));
    // It is updated again, and the last hour is read.
    assert_eq!(since(&[(1, 50), (2, 50)], &[(3, 11)]), None);
}
