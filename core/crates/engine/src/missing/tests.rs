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

fn texts(missing: &Missing) -> Vec<String> {
    let unknown = missing.unknown.iter();
    unknown.map(|it| it.text("Agent A", &Zone::utc())).collect()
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
        gap(NOON - DAY, uncounted("usage.b"), "2.1.10", 5),
        gap(NOON - DAY, uncounted("usage.a"), "2.1.10", 5),
    ];
    keep(&machine, "a", false, gaps);
    let of = |span| missing(&machine.store, span, UtcMs(NOON)).unwrap();
    assert_eq!(of(day(0)), Missing::default());
    assert_eq!(
        texts(&of(day(3))),
        [
            "One line of Agent A 2.1.10 is of a kind that this Pacer does not know, on \
             2026-12-15, so what was used there is missing. Run `pacer update`. If it is still \
             said then, tell us: https://github.com/EricAndrechek/Pacer/issues"
        ]
    );
    let whole = texts(&of(None));
    assert!(whole[0].starts_with("3 lines of Agent A 2.1.9 to 2.1.10 are of a kind"));
    assert!(whole[0].contains(", from 2026-12-15 to 2026-12-17, "));
    assert!(whole[1].starts_with(
        "Agent A 2.1.10 reports something that this Pacer does not count (usage.a, usage.b), on \
         2026-12-17, so more was used than is shown. Run"
    ));
    assert_eq!(whole.len(), 2);
}

#[test]
fn what_is_deleted_is_not_made_good_by_an_update() {
    let machine = Machine::new();
    let gaps = || vec![gap(NOON, Why::Unknown, "", 1)];
    keep(&machine, "a", true, gaps());
    let [text] = &texts(&all(&machine))[..] else {
        panic!()
    };
    assert!(text.ends_with("is missing. Its transcripts are deleted, so that stays so."));
    assert!(text.starts_with("One line of Agent A is of a kind"));
    keep(&machine, "b", false, gaps());
    assert!(texts(&all(&machine))[0].contains("pacer update"));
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
    let said = |machine: &Machine, span| {
        let found = missing(&machine.store, span, UtcMs(NOON)).unwrap();
        texts(&found)
    };
    let expected = "Agent A 3.0.0 writes what it uses in a way that this Pacer does not know, so \
                    nothing since 2026-12-17 is counted. Run";
    for span in [None, day(0), day(1)] {
        assert!(said(&machine, span)[0].starts_with(expected));
    }
    assert!(said(&machine, day(2)).is_empty());

    // A session that an older version still has open.
    work(&mut machine, NOON - DAY, 4);
    assert!(said(&machine, None)[0].starts_with(expected));
    // As much of one as of the other: some of it is counted.
    work(&mut machine, NOON - DAY, 95);
    assert!(said(&machine, None)[0].starts_with("80 lines of Agent A 3.0.0 are of a kind"));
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
