use std::collections::{BTreeMap, BTreeSet};

use proptest::prelude::*;

use super::*;
use crate::Fact;

fn request(message: Option<&str>, at: i64, finished: bool, output: u64) -> Request {
    Request {
        provider: ProviderId::new("claude-code"),
        writer: WriterId::new("w1"),
        other_writers: vec![],
        source: SourceId::new(TRANSCRIPT),
        reader: 1,
        at: UtcMs(at),
        id: RequestId::new("req_1", message.map(String::from)),
        session: Some(SessionId::new("s1")),
        other_sessions: vec![],
        turn: None,
        model: Some(ModelId::new("model-a")),
        folder: None,
        other_folders: vec![],
        login: None,
        client: None,
        finished,
        tokens: Tokens {
            input: Some(3),
            output: Some(output),
            ..Tokens::default()
        },
        speed: None,
        region: None,
        cost: None,
        extras: Extras::default(),
    }
}

/// As telemetry would say it: no message, no folder.
fn pushed(at: i64, finished: bool, output: u64) -> Request {
    Request {
        source: SourceId::new("telemetry"),
        ..request(None, at, finished, output)
    }
}

fn kept(copies: &[Request]) -> Request {
    let merged = copies.iter().cloned().map(Fact::from).reduce(Fact::merge);
    let Some(Fact::Request(kept)) = merged else {
        panic!("a request stays a request")
    };
    kept
}

#[test]
fn a_stream_keeps_its_finished_copy() {
    // The shape Claude Code writes: output 1, 1, then 289 with a stop reason.
    let stream = [
        request(Some("m"), 10, false, 1),
        request(Some("m"), 12, false, 1),
        request(Some("m"), 13, true, 289),
    ];
    assert_eq!(kept(&stream), stream[2]);
    // Finished beats a larger output, and the larger output beats the earlier.
    assert_eq!(
        kept(&[request(Some("m"), 1, false, 900), stream[2].clone()]),
        stream[2]
    );
    assert_eq!(
        kept(&[
            request(Some("m"), 1, false, 1),
            request(Some("m"), 2, false, 5)
        ])
        .tokens
        .output,
        Some(5)
    );
}

#[test]
fn a_replay_keeps_the_earliest_copy() {
    let first = request(Some("m"), 10, true, 289);
    let replay = Request {
        session: Some(SessionId::new("s0")),
        ..request(Some("m"), 20, true, 289)
    };
    let both = kept(&[replay.clone(), first.clone()]);
    // Where else it was is not forgotten.
    assert_eq!(both.other_sessions, [SessionId::new("s0")]);
    assert_eq!(
        Request {
            other_sessions: vec![],
            ..both.clone()
        },
        first
    );
    assert_eq!(kept(&[both.clone(), replay, first]), both);
}

#[test]
fn a_newer_reader_corrects_a_count_that_was_too_large() {
    let wrong = request(Some("m"), 10, true, 900);
    let right = Request {
        reader: 2,
        ..request(Some("m"), 10, true, 289)
    };
    for copies in [[&wrong, &right], [&right, &wrong]] {
        assert_eq!(kept(&copies.map(Clone::clone)), right);
    }
    // A newer reader that saw only the beginning corrects nothing.
    let cut = Request {
        finished: false,
        ..right
    };
    assert_eq!(kept(&[cut, wrong.clone()]), wrong);
}

#[test]
fn telemetry_stands_in_until_the_transcript_arrives() {
    let mut pushed = pushed(10, true, 289);
    pushed.cost = Some(ReportedCost {
        amount: 0.25,
        unit: Unit::usd(),
        extras: Extras::default(),
    });
    assert_eq!(settle(vec![pushed.clone()]), vec![pushed.clone()]);

    let mut written = request(Some("m"), 11, true, 289);
    written.folder = Some("/w/acme".into());
    written.writer = WriterId::new("w2");
    let settled = settle(vec![pushed.clone(), written.clone()]);
    assert_eq!(settled.len(), 1);
    assert_eq!(settled[0].at, written.at);
    assert_eq!(settled[0].folder, written.folder);
    assert_eq!(settled[0].cost, pushed.cost);
    // Whichever machine knows the account or the folder is asked.
    assert!(settled[0].writers().map(WriterId::as_str).eq(["w1", "w2"]));

    // A transcript whose last line never came: the push has the real output,
    // the transcript still has the folder.
    let cut = Request {
        finished: false,
        tokens: Tokens {
            output: Some(1),
            ..Tokens::default()
        },
        ..written
    };
    let settled = settle(vec![cut.clone(), pushed]);
    assert_eq!(
        (settled[0].tokens.output, settled[0].finished),
        (Some(289), true)
    );
    assert_eq!(settled[0].folder, cut.folder);
    // It is still found under the transcript's key.
    assert!(settled[0].is_same_fact(&cut));
}

/// Both stay whole in the store, whatever version read them: the numbers of two
/// programs' versions say nothing about each other.
#[test]
fn sources_are_not_merged_into_one_copy() {
    let written = request(None, 10, true, 289);
    let pushed = Request {
        reader: 9,
        ..pushed(10, true, 290)
    };
    assert_ne!(written.key(), pushed.key());
    assert_eq!(written.group(), pushed.group());
    let settled = settle(vec![pushed.clone(), written.clone()]);
    assert_eq!(settled, std::slice::from_ref(&written));
    // A count the transcript's reader could not make out is the other's.
    let odd = Request {
        tokens: Tokens::default(),
        ..written
    };
    assert_eq!(settle(vec![pushed, odd])[0].tokens.output, Some(290));
}

/// A finished line that says nothing of its input, as its `usage` has another form. Cache is
/// most of what is used, and the push has it.
#[test]
fn input_that_the_transcript_does_not_say_is_the_pushs() {
    let mut said = pushed(10, true, 1000);
    said.tokens = Tokens {
        cache_read: Some(70),
        cache_write_5m: Some(0),
        cache_write_1h: Some(30),
        ..said.tokens
    };
    let written = |tokens| Request {
        tokens,
        ..request(Some("m"), 11, true, 0)
    };
    let of = |tokens: Tokens| {
        let settled = settle(vec![said.clone(), written(tokens.clone())]);
        assert_eq!(settle(vec![written(tokens), said.clone()]), settled);
        settled[0].tokens.clone()
    };
    assert_eq!(of(Tokens::default()), said.tokens);
    let output = Some(999);
    let only_output = Tokens {
        output,
        ..Tokens::default()
    };
    let expected = Tokens {
        output,
        ..said.tokens.clone()
    };
    assert_eq!(of(only_output), expected);

    // Where it says one kind, the push may have the same tokens under another.
    let one = Some(1);
    for some in [
        Tokens {
            input: one,
            ..Tokens::default()
        },
        Tokens {
            input_mixed: one,
            ..Tokens::default()
        },
        Tokens {
            cache_read: one,
            ..Tokens::default()
        },
        Tokens {
            cache_write_5m: one,
            ..Tokens::default()
        },
        Tokens {
            cache_write_1h: one,
            ..Tokens::default()
        },
    ] {
        let expected = Tokens {
            output: said.tokens.output,
            ..some.clone()
        };
        assert_eq!(of(some), expected);
    }
}

#[test]
fn two_messages_of_one_request_both_count() {
    let copies = vec![
        request(Some("m2"), 2, true, 5),
        pushed(1, true, 4),
        request(Some("m1"), 1, true, 4),
    ];
    let outputs: Vec<_> = settle(copies)
        .iter()
        .map(|copy| copy.tokens.output)
        .collect();
    assert_eq!(outputs, [Some(4), Some(5)]);
}

#[test]
fn a_push_goes_to_the_message_that_was_finished() {
    let copies = vec![
        request(Some("m1"), 1, false, 1),
        pushed(2, true, 289),
        request(Some("m2"), 2, true, 289),
    ];
    let outputs: Vec<_> = settle(copies)
        .iter()
        .map(|copy| copy.tokens.output)
        .collect();
    assert_eq!(outputs, [Some(1), Some(289)]);
}

/// A session that was forked begins with copies of what was said before, and some of those say
/// that they are finished and that nothing was used.
#[test]
fn a_copy_with_nothing_but_zeros_takes_the_place_of_none_that_has_tokens() {
    let nothing = |reader| Request {
        reader,
        tokens: Tokens {
            input: Some(0),
            output: Some(0),
            cache_read: Some(0),
            ..Tokens::default()
        },
        ..request(Some("m"), 10, true, 0)
    };
    for told in [
        request(Some("m"), 12, true, 289),
        request(Some("m"), 12, false, 1),
    ] {
        for nothing in [nothing(1), nothing(2)] {
            for copies in [[&told, &nothing], [&nothing, &told]] {
                assert_eq!(kept(&copies.map(Clone::clone)), told);
            }
        }
        // Nor when another source has the one with tokens: the old store of the Mac's app has
        // the same ids, and telemetry names no message.
        let old = Request {
            source: SourceId::new("mac-store"),
            finished: false,
            ..told.clone()
        };
        let pushed = pushed(11, true, 289);
        for (other, output) in [(old, told.tokens.output), (pushed, Some(289))] {
            for copies in [
                vec![nothing(3), other.clone()],
                vec![other.clone(), nothing(3)],
            ] {
                let settled = settle(copies);
                assert_eq!(settled.len(), 1);
                assert_eq!(settled[0].tokens.output, output);
                assert_eq!(settled[0].tokens.input, Some(3));
            }
        }
    }
    // Where no copy says more, it is as good as any other.
    let settled = settle(vec![nothing(1), pushed(11, true, 0)]);
    assert_eq!((settled.len(), settled[0].at), (1, UtcMs(10)));
    // One that could not be read says nothing at all, which is something else than zero.
    let unread = Request {
        tokens: Tokens::default(),
        ..request(Some("m"), 10, true, 0)
    };
    assert_eq!(
        kept(&[unread.clone(), request(Some("m"), 12, false, 1)]),
        unread
    );
}

/// The old store of the Mac's app never says whether an answer was finished, so a push finds
/// none of its messages finished. It knows of no messages, and has all of the request or less.
#[test]
fn a_push_counts_for_a_whole_request_or_not_at_all() {
    let old = |message, output| Request {
        source: SourceId::new("mac-store"),
        ..request(Some(message), 1, false, output)
    };
    let sums = |copies: &[Request]| {
        let mut turned = copies.to_vec();
        turned.reverse();
        let settled = settle(copies.to_vec());
        assert_eq!(settle(turned), settled);
        let tokens = settled.iter().map(|copy| &copy.tokens);
        let sum = |of: fn(&Tokens) -> Option<u64>| tokens.clone().filter_map(of).sum::<u64>();
        (settled.len(), sum(|it| it.input), sum(|it| it.output))
    };
    let both = [old("m1", 100), old("m2", 200)];
    // With what telemetry says was written, and what then counts: all that the two say
    // together, or all that telemetry does.
    for (output, counts) in [
        (7, (2, 6, 300)),
        (200, (2, 6, 300)),
        (300, (2, 6, 300)),
        (301, (2, 3, 301)),
    ] {
        let [one, other] = both.clone();
        assert_eq!(sums(&[one, pushed(2, true, output), other]), counts);
    }
    // One message is the whole of it. A push that has less than it changes nothing.
    assert_eq!(sums(&[old("m1", 100), pushed(2, true, 200)]), (1, 3, 200));
    assert_eq!(sums(&[old("m1", 100), pushed(2, true, 40)]), (1, 3, 100));
    // The calls of one answer are parts of it like messages are.
    let first = Request {
        id: RequestId::new("req_1", Some("m1".into())).part(0),
        ..old("m1", 50)
    };
    let calls = [first, old("m1", 100)];
    assert_eq!(
        sums(&[&calls[..], &[pushed(2, true, 120)]].concat()),
        (2, 6, 150)
    );
    assert_eq!(
        sums(&[&calls[..], &[pushed(2, true, 190)]].concat()),
        (2, 3, 190)
    );
    // It can also be a transcript that nobody saw the end of.
    let cut = [
        request(Some("m1"), 1, false, 100),
        request(Some("m2"), 1, false, 200),
    ];
    assert_eq!(
        sums(&[&cut[..], &[pushed(2, true, 200)]].concat()),
        (2, 6, 300)
    );
}

#[test]
fn a_request_without_an_id_is_one_on_every_machine() {
    let known_as = |id: &str, writer| Request {
        id: RequestId::known_as(id),
        writer: WriterId::new(writer),
        ..request(None, 1, true, 1)
    };
    let both = kept(&[known_as("line-9", "w2"), known_as("line-9", "w1")]);
    assert!(both.writers().map(WriterId::as_str).eq(["w1", "w2"]));
    assert!(Fact::from(both).check().is_ok());
    // Whatever it is known as, it is not taken for a request with such an id.
    assert_ne!(
        known_as("req_1", "w1").key(),
        request(None, 1, true, 1).key()
    );
    assert_ne!(
        known_as("m", "w1").group(),
        request(Some("m"), 1, true, 1).group()
    );
    let nameless = Request {
        id: RequestId::new("", None),
        ..request(None, 1, true, 1)
    };
    assert!(Fact::from(nameless).check().is_err());
}

fn any_copy() -> impl Strategy<Value = Request> {
    let folder = prop::option::of(prop::sample::select(vec!["/w/acme", "/w/globex"]));
    let message = prop::option::of(prop::sample::select(vec!["m1", "m2"]));
    let writer = prop::sample::select(vec!["w1", "w2", "w3"]);
    let sources = vec![TRANSCRIPT, "mac-store", "telemetry"];
    let read_by = (prop::sample::select(sources), 1u32..4);
    let numbers = (any::<bool>(), prop::option::of(0u64..3), 0u64..3);
    (
        message,
        0i64..3,
        numbers,
        folder,
        prop::option::of(0u8..3),
        writer,
        read_by,
        any::<bool>(),
    )
        .prop_map(
            |(
                message,
                at,
                (finished, output, input),
                folder,
                session,
                writer,
                (source, reader),
                timed,
            )| {
                let mut made = Request {
                    writer: WriterId::new(writer),
                    source: SourceId::new(source),
                    reader,
                    folder: folder.map(String::from),
                    session: session.map(|n| SessionId::new(format!("s{n}"))),
                    ..request(message, at, finished, 0)
                };
                (made.tokens.input, made.tokens.output) = (Some(input), output);
                if made.source.as_str() == "telemetry" {
                    made.id = RequestId::new("req_1", None);
                }
                if timed {
                    made.extras
                        .set(&made.provider.clone(), "ttft_ms", at.into());
                }
                made
            },
        )
}

/// What a store holds: one copy under each key.
type Stored = BTreeMap<FactKey, Fact>;

fn merged(mine: &Stored, theirs: &Stored) -> Stored {
    let mut all = mine.clone();
    for (key, fact) in theirs {
        let fact = match all.remove(key) {
            Some(known) => known.merge(fact.clone()),
            None => fact.clone(),
        };
        all.insert(key.clone(), fact);
    }
    all
}

fn counted(stored: &Stored) -> Vec<Request> {
    let mut groups: BTreeMap<FactKey, Vec<Request>> = BTreeMap::new();
    for fact in stored.values() {
        let Fact::Request(request) = fact else {
            panic!("a request stays a request")
        };
        groups
            .entry(request.group())
            .or_default()
            .push(request.clone());
    }
    groups.into_values().flat_map(settle).collect()
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 400, ..ProptestConfig::default() })]

    /// Copies of two sources and three versions of their readers, put together in
    /// every order and in every grouping there is: each one could be a store of its
    /// own, and any two stores that were put together are put together with any other.
    #[test]
    fn every_order_and_every_grouping_give_one_history(
        copies in prop::collection::vec(any_copy(), 1..6),
    ) {
        // By which of the copies are in it, as bits.
        let mut stores: Vec<Stored> = vec![Stored::new()];
        for these in 1usize..1 << copies.len() {
            let mut ways = Vec::new();
            if these.is_power_of_two() {
                let copy = Fact::from(copies[these.ilog2() as usize].clone());
                ways.push(Stored::from([(copy.key(), copy)]));
            }
            let mut some = (these - 1) & these;
            while some > 0 {
                ways.push(merged(&stores[some], &stores[these & !some]));
                some = (some - 1) & these;
            }
            let first = ways.swap_remove(0);
            for way in &ways {
                prop_assert_eq!(way, &first);
            }
            // Nor does anything change that comes again.
            prop_assert_eq!(&merged(&first, &first), &first);
            prop_assert_eq!(&merged(&first, &stores[these & (these - 1)]), &first);
            stores.push(first);
        }
        let Some(all) = stores.pop() else { panic!("at least one") };

        for (key, fact) in &all {
            let Fact::Request(kept) = fact else { panic!("a request stays a request") };
            prop_assert!(fact.check().is_ok());
            let same: Vec<_> = copies.iter().filter(|copy| copy.key() == *key).collect();
            // Who has it and where else it was is known from all of them…
            let writers: BTreeSet<_> = same.iter().map(|copy| &copy.writer).collect();
            prop_assert_eq!(kept.writers().collect::<Vec<_>>(), Vec::from_iter(writers));
            let sessions: BTreeSet<_> = same.iter().filter_map(|copy| copy.session.as_ref()).collect();
            let known: BTreeSet<_> = kept.session.iter().chain(&kept.other_sessions).collect();
            prop_assert_eq!(known, sessions);
            let folders: BTreeSet<_> = same.iter().filter_map(|copy| copy.folder.as_ref()).collect();
            let known: BTreeSet<_> = kept.folder.iter().chain(&kept.other_folders).collect();
            prop_assert_eq!(known, folders);
            // …and everything else from one, read by the newest reader that saw its end.
            let content = |copy: &Request| Request {
                writer: WriterId::new(""),
                other_writers: vec![],
                other_sessions: vec![],
                other_folders: vec![],
                ..copy.clone()
            };
            prop_assert!(same.iter().any(|copy| content(copy) == content(kept)));
            let newest = |copy: &Request| {
                (!copy.tokens.is_only_zeros(), copy.finished, copy.reader)
            };
            prop_assert_eq!(Some(newest(kept)), same.iter().map(|copy| newest(copy)).max());
        }

        // What is counted has the key of a stored copy, each once, and every message
        // is counted once whatever a push adds.
        let one_way = counted(&all);
        for one in &one_way {
            prop_assert!(all.contains_key(&one.key()));
        }
        let ids: BTreeSet<_> = one_way.iter().map(|one| one.id.message()).collect();
        prop_assert_eq!(ids.len(), one_way.len());
        let messages: BTreeSet<_> = copies.iter().filter_map(|copy| copy.id.message()).collect();
        prop_assert_eq!(one_way.len(), messages.len().max(1));
        // Nor is more counted of any kind than those say that know the messages, of each one
        // whoever says the most, or than a push does.
        for of in [|it: &Tokens| it.input, |it: &Tokens| it.output] {
            let of = |copy: &Request| of(&copy.tokens).unwrap_or(0);
            let mut most: BTreeMap<Option<&str>, u64> = BTreeMap::new();
            for fact in all.values() {
                let Fact::Request(copy) = fact else { panic!("a request stays a request") };
                let most = most.entry(copy.id.message()).or_default();
                *most = (*most).max(of(copy));
            }
            let pushed = most.remove(&None).unwrap_or(0);
            let counted: u64 = one_way.iter().map(of).sum();
            prop_assert!(counted <= most.values().sum::<u64>().max(pushed));
        }
        let mut turned: Vec<_> = all.into_values().collect();
        turned.reverse();
        let turned = turned.into_iter().map(|fact| match fact {
            Fact::Request(request) => request,
            _ => panic!("a request stays a request"),
        });
        prop_assert_eq!(settle(turned.collect()), one_way);
    }
}
