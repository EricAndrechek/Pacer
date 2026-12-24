#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, sync_channel};
use std::time::Instant;

use pacer_daemon::answers::Answers;
use pacer_daemon::{Keep, LimitsOnline, Midnights};
use pacer_domain::{AccountId, Amount, Fact, Switcher, WriterId};
use pacer_forecast::forecast;
use pacer_ports::testing::{FlatRules, ManualClock, MemoryStore};
use pacer_ports::{Batch, Store, Views, WriterRole};
use serde_json::{Value, json};

use super::*;

/// 2026-03-07 12:00 UTC.
const NOW: i64 = 1_772_884_800_000;
const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
const LENGTH: i64 = 5 * HOUR;
/// The window that is open now is half over.
const OPEN: i64 = NOW + LENGTH / 2;
/// How long a test waits for the thread before it fails. Long, as it only bounds a hang: a
/// debug build of 120 days of two accounts took over 20 s on a shared macOS runner while every
/// other test ran beside it (2026-12-23), and is about 3 s on a laptop.
const WAIT: Duration = Duration::from_secs(120);

fn reading(account: &str, at: i64, percent: f64, resets: i64) -> LimitReading {
    let reading = json!({ "provider": "agent-a", "writer": "w1", "at": at, "source": "plugin",
        "account": format!("maker/{account}"), "window": "hours", "window_kind": "fixed",
        "length_ms": LENGTH, "scope": "account", "fraction": percent / 100.0, "resets": resets });
    serde_json::from_value(reading).unwrap()
}

/// A window that resets then, read every half hour until `until`, as it rises to `top`.
fn window(account: &str, resets: i64, top: f64, until: i64) -> Vec<LimitReading> {
    let start = resets - LENGTH;
    let times = (1..=10).map(|nth| start + nth * LENGTH / 10 - MINUTE);
    let times = times.take_while(|at| *at <= until);
    #[allow(clippy::cast_precision_loss)]
    let level = |at: i64| top * (at - start) as f64 / LENGTH as f64;
    times
        .map(|at| reading(account, at, level(at), resets))
        .collect()
}

/// So many windows that are over, each a little fuller than the one before, and the one that
/// is open, as far as `now`.
fn history(account: &str, over: i64, open: i64, now: i64) -> Vec<LimitReading> {
    let mut all = vec![];
    for ago in (1..=over).rev() {
        #[allow(clippy::cast_precision_loss)]
        let top = 40.0 + (ago % 4) as f64 * 15.0;
        all.extend(window(account, open - ago * LENGTH, top, now));
    }
    all.extend(window(account, open, 80.0, now));
    all
}

fn limit(account: &str) -> LimitId {
    reading(account, 0, 0.0, 1).limit()
}

fn kind(accounts: &[&str]) -> Kind {
    named("agent-a|hours", accounts)
}

fn named(name: &str, accounts: &[&str]) -> Kind {
    Kind {
        name: name.to_owned(),
        accounts: accounts
            .iter()
            .map(|account| Holder {
                account: Some(AccountId::new(format!("maker/{account}"))),
                limits: vec![limit(account)],
            })
            .collect(),
    }
}

/// One read of the store: of which limit, from when on, and how many readings it gave.
#[derive(Debug, Clone, PartialEq)]
struct Read1 {
    limit: LimitId,
    since: i64,
    gave: usize,
}

/// Of `readings`, a page as a store gives it: those heard in `time` in the order they were
/// heard, about `most` of them, and never a minute in two pages.
fn page_of_these(readings: &[LimitReading], time: &Range<UtcMs>, most: usize) -> Readings {
    let mut within: Vec<&LimitReading> =
        readings.iter().filter(|it| time.contains(&it.at)).collect();
    within.sort_by_key(|it| it.at);
    let minute = |reading: &LimitReading| reading.at.0.div_euclid(LIMIT_BUCKET_MS);
    let full = within.get(most.max(1) - 1).map(|it| minute(it));
    let end = within
        .iter()
        .position(|it| full.is_some_and(|full| minute(it) > full));
    let more_from = end.map(|end| UtcMs(minute(within[end]) * LIMIT_BUCKET_MS));
    within.truncate(end.unwrap_or(usize::MAX));
    Readings {
        readings: within.into_iter().cloned().collect(),
        more_from,
    }
}

/// A forecaster that reads from `readings`, writing down each read, and waits before each read
/// for as long as somebody holds `gate` shut. A read of a limit in `broken` panics, and every
/// read fails while `full` says so.
struct World {
    readings: Arc<Mutex<BTreeMap<LimitId, Vec<LimitReading>>>>,
    gate: Arc<Mutex<Option<Receiver<()>>>>,
    reads: Arc<Mutex<Vec<Read1>>>,
    broken: Arc<Mutex<BTreeSet<LimitId>>>,
    full: Arc<AtomicBool>,
    said: Arc<Mutex<Vec<String>>>,
    told: Receiver<()>,
    clock: Arc<ManualClock>,
    foresight: Foresight,
}

impl World {
    fn new() -> Self {
        let readings: Arc<Mutex<BTreeMap<LimitId, Vec<LimitReading>>>> = Arc::default();
        let gate: Arc<Mutex<Option<Receiver<()>>>> = Arc::default();
        let reads: Arc<Mutex<Vec<Read1>>> = Arc::default();
        let broken: Arc<Mutex<BTreeSet<LimitId>>> = Arc::default();
        let full: Arc<AtomicBool> = Arc::default();
        let said: Arc<Mutex<Vec<String>>> = Arc::default();
        let (tell, told) = sync_channel(100);
        let (them, shut) = (Arc::clone(&readings), Arc::clone(&gate));
        let (counted, wrong, no_room) =
            (Arc::clone(&reads), Arc::clone(&broken), Arc::clone(&full));
        // A page at a time.
        let page = move |limit: &LimitId, time: Range<UtcMs>, most: usize| {
            if let Some(gate) = lock(&shut).as_ref() {
                gate.recv().unwrap();
            }
            assert!(!lock(&wrong).contains(limit), "as the test has it");
            if no_room.load(Atomic::Relaxed) {
                return Err(pacer_ports::StoreError::Full);
            }
            let page = page_of_these(
                lock(&them).get(limit).map_or(&[], Vec::as_slice),
                &time,
                most,
            );
            lock(&counted).push(Read1 {
                limit: limit.clone(),
                since: time.start.0,
                gave: page.readings.len(),
            });
            Ok(page)
        };
        let clock = Arc::new(ManualClock::at(UtcMs(NOW)));
        let says = Arc::clone(&said);
        let foresight = Foresight::new(
            Box::new(page),
            Arc::clone(&clock) as Arc<dyn Clock>,
            Box::new(move || _ = tell.try_send(())),
            Box::new(move |it| lock(&says).push(it.to_owned())),
        )
        .restless();
        Self {
            readings,
            gate,
            reads,
            broken,
            full,
            said,
            told,
            clock,
            foresight,
        }
    }

    fn put(&self, account: &str, readings: Vec<LimitReading>) {
        lock(&self.readings).insert(limit(account), readings);
    }

    fn add(&self, account: &str, more: LimitReading) {
        let mut readings = lock(&self.readings);
        readings.entry(limit(account)).or_default().push(more);
    }

    /// As `/v1/limits` has each of `kind`'s accounts at `now`: from its newest reading.
    fn asks(&self, kind: &Kind, now: i64) -> Vec<Ask> {
        let readings = lock(&self.readings);
        let of = |(holder, it): (usize, &Holder)| {
            let all = readings.get(&it.limits[0]);
            let newest = all.and_then(|all| {
                let then = all.iter().filter(|it| it.at.0 <= now);
                then.max_by_key(|it| it.at)
            });
            Ask {
                holder,
                percent: newest.map_or(0.0, |it| it.amount.used_fraction().unwrap() * 100.0),
                resets: newest.and_then(|it| it.resets),
                length_ms: LENGTH,
            }
        };
        kind.accounts.iter().enumerate().map(of).collect()
    }

    fn ask(&self, kind: &Kind, revision: u64, now: i64) -> Vec<Outlook> {
        let asks = self.asks(kind, now);
        self.ask_of(kind, &asks, revision, now)
    }

    fn ask_of(&self, kind: &Kind, asks: &[Ask], revision: u64, now: i64) -> Vec<Outlook> {
        let zone = Zone::utc();
        self.foresight
            .at_reset(kind, asks, Revision(revision), &zone, UtcMs(now))
    }

    /// What it says once it has told that it worked it out.
    fn worked_out(&self, kind: &Kind, revision: u64) -> Vec<Outlook> {
        self.told.recv_timeout(WAIT).unwrap();
        self.ask(kind, revision, NOW)
    }

    /// Until the thread is done with `kind` at `revision`, which it tells nobody of.
    fn until_done(&self, kind: &Kind, revision: u64) {
        self.until(kind, |model| model.of == Revision(revision));
    }

    /// Until the thread has left what `kind` goes by so.
    fn until(&self, kind: &Kind, is_done: impl Fn(&Model) -> bool) {
        let start = Instant::now();
        loop {
            {
                let kinds = lock(&self.foresight.shared.kinds);
                let kept = &kinds[&kind.name];
                if !kept.away && kept.model.as_deref().is_some_and(&is_done) {
                    return;
                }
            }
            assert!(start.elapsed() < WAIT, "never done");
            thread::yield_now();
        }
    }

    fn built(&self) -> usize {
        self.foresight.shared.built.load(Atomic::Relaxed)
    }

    fn reads(&self) -> Vec<Read1> {
        std::mem::take(&mut *lock(&self.reads))
    }

    fn is_started(&self) -> bool {
        !matches!(*lock(&self.foresight.work), Work::NotYet)
    }
}

fn said(outlook: &Outlook) -> &AtReset {
    match outlook {
        Outlook::Said(said) => said,
        Outlook::Unsaid(why) => panic!("nothing said: {why:?}"),
    }
}

const BUILDING: Outlook = Outlook::Unsaid(Unsaid::Building);

#[test]
fn what_takes_long_is_worked_out_where_nobody_waits() {
    let world = World::new();
    world.put("acme", history("acme", 8, OPEN, NOW));
    world.put("globex", history("globex", 6, OPEN, NOW));
    let (open, shut) = sync_channel(10);
    *lock(&world.gate) = Some(shut);
    let both = kind(&["acme", "globex"]);
    let start = Instant::now();
    assert_eq!(world.ask(&both, 1, NOW), [BUILDING, BUILDING]);
    // Still reading: it answers at once all the same.
    assert_eq!(world.ask(&both, 1, NOW), [BUILDING, BUILDING]);
    let waiting = start.elapsed();
    eprintln!("an ask while it is building: {:?}", waiting / 2);
    assert!(waiting < Duration::from_millis(500), "{waiting:?}");
    assert!(world.told.try_recv().is_err());
    open.send(()).unwrap();
    open.send(()).unwrap();
    let outlooks = world.worked_out(&both, 1);
    let acme = said(&outlooks[0]);
    let globex = said(&outlooks[1]);
    assert_eq!(acme.resets, UtcMs(OPEN));
    assert!(
        !acme.rule.is_empty() && !acme.rule.contains(' '),
        "{}",
        acme.rule
    );
    assert!(
        acme.percent >= 40.0 && globex.percent >= 40.0,
        "{outlooks:?}"
    );
    // As the forecast of the same series says.
    let series = |account| Series::of(&lock(&world.readings)[&limit(account)]).unwrap();
    let alone = forecast(
        &series("acme"),
        &[series("globex")],
        &Zone::utc(),
        UtcMs(NOW),
    );
    assert_eq!(alone.unwrap().at_reset, acme.percent);
    assert_eq!(world.built(), 1);
    // Told once, of the two who heard "building".
    assert!(world.told.recv_timeout(Duration::from_millis(100)).is_err());

    // Kept, an ask takes only what happened since the last one.
    let start = Instant::now();
    for second in 0..100 {
        let outlooks = world.ask(&both, 1, NOW + second * 1000);
        assert!(matches!(outlooks[0], Outlook::Said(_)));
    }
    let each = start.elapsed() / 100;
    eprintln!("an ask of two accounts, kept: {each:?}");
    assert!(each < Duration::from_millis(50), "{each:?}");
    assert_eq!(world.built(), 1);
    assert!(world.foresight.bytes() > 0);
    assert!(lock(&world.said).is_empty());
}

#[test]
fn nothing_is_started_until_somebody_asks() {
    let world = World::new();
    world.put("acme", history("acme", 8, OPEN, NOW));
    world.foresight.heard(UtcMs(NOW));
    world.foresight.heard(UtcMs(i64::MIN));
    world.foresight.kinds_now(&["agent-a|hours"]);
    assert_eq!(world.foresight.bytes(), 0);
    assert!(!world.is_started());
    assert!(world.reads().is_empty());
    assert!(world.told.recv_timeout(Duration::from_millis(100)).is_err());
    // Of a limit that has no reset, nothing is worked out either.
    let acme = kind(&["acme"]);
    let no_reset = Ask {
        holder: 0,
        percent: 10.0,
        resets: None,
        length_ms: LENGTH,
    };
    let outlooks = world.ask_of(&acme, &[no_reset], 1, NOW);
    assert_eq!(outlooks, [Outlook::Unsaid(Unsaid::NoReset)]);
}

#[test]
fn what_is_read_since_is_taken_on_and_meanwhile_what_there_was_is_said() {
    let world = World::new();
    world.put("acme", history("acme", 8, OPEN, NOW - 40 * MINUTE));
    let acme = kind(&["acme"]);
    assert_eq!(world.ask(&acme, 1, NOW), [BUILDING]);
    let before = said(&world.worked_out(&acme, 1)[0]).clone();
    let first = world.reads();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].since, i64::MIN);

    // A reading that is new, and under what was said: that holds until it is taken in.
    let level = said_level(&world, "acme");
    world.add("acme", reading("acme", NOW - MINUTE, level + 1.0, OPEN));
    assert_eq!(world.ask(&acme, 2, NOW), [Outlook::Said(before.clone())]);
    world.until_done(&acme, 2);
    // Nobody heard "building": nobody is told.
    assert!(world.told.recv_timeout(Duration::from_millis(100)).is_err());
    // Only what was heard in the last hour was read again, and it was taken on.
    let again = world.reads();
    assert_eq!(again.len(), 1, "{again:?}");
    assert_eq!(again[0].since, NOW - LATE_MS);
    assert_eq!(again[0].gave, 1, "{again:?}");
    assert_eq!(world.built(), 1);
    let after = said(&world.ask(&acme, 2, NOW)[0]).clone();
    assert!(after.percent >= level + 1.0, "{after:?}");

    // One over what was said: being worked out, and told of once it is.
    world.add("acme", reading("acme", NOW - MINUTE / 2, 70.0, OPEN));
    let mut asks = world.asks(&acme, NOW);
    asks[0].percent = 70.0;
    assert_eq!(world.ask_of(&acme, &asks, 3, NOW), [BUILDING]);
    let latest = said(&world.worked_out(&acme, 3)[0]).clone();
    assert!(latest.percent >= 70.0, "{latest:?}");
    assert_eq!(world.built(), 1);
    assert!(world.told.recv_timeout(Duration::from_millis(100)).is_err());
}

/// The level of the newest reading of `account`.
fn said_level(world: &World, account: &str) -> f64 {
    let readings = lock(&world.readings);
    let newest = readings[&limit(account)].iter().max_by_key(|it| it.at);
    newest.unwrap().amount.used_fraction().unwrap() * 100.0
}

#[test]
fn of_months_only_what_is_new_is_read_again() {
    let world = World::new();
    // Half a year of windows, read every half hour.
    let over = 180 * DAY / LENGTH;
    world.put("acme", history("acme", over, OPEN, NOW - 10 * MINUTE));
    world.put("globex", history("globex", 30, OPEN, NOW - 10 * MINUTE));
    let both = kind(&["acme", "globex"]);
    world.ask(&both, 1, NOW);
    let start = Instant::now();
    world.worked_out(&both, 1);
    let built = start.elapsed();
    let all: usize = world.reads().iter().map(|it| it.gave).sum();
    let bytes = world.foresight.bytes();
    eprintln!("{all} readings: worked out in {built:?}, kept in {bytes} bytes");

    world.add("acme", reading("acme", NOW - MINUTE, 79.0, OPEN));
    world.ask(&both, 2, NOW);
    let start = Instant::now();
    world.until_done(&both, 2);
    let taken_on = start.elapsed();
    let reads = world.reads();
    let read: usize = reads.iter().map(|it| it.gave).sum();
    eprintln!("then {read} readings read again, taken in in {taken_on:?}");
    assert!(
        reads.iter().all(|it| it.since == NOW - LATE_MS),
        "{reads:?}"
    );
    assert!(read <= 6, "{reads:?}");
    assert_eq!(world.built(), 1);

    // Of one that came hours after it was heard, all of it is read again, a page at a time:
    // each from the beginning, and every reading once.
    world.add("globex", reading("globex", NOW - 3 * HOUR, 30.0, OPEN));
    world.foresight.heard(UtcMs(NOW - 3 * HOUR));
    world.ask(&both, 3, NOW);
    world.until_done(&both, 3);
    let reads = world.reads();
    let first = reads.iter().filter(|it| it.since == i64::MIN);
    assert_eq!(first.count(), 2, "{reads:?}");
    assert!(reads.len() > 2, "{reads:?}");
    let every: usize = lock(&world.readings).values().map(Vec::len).sum();
    assert_eq!(reads.iter().map(|it| it.gave).sum::<usize>(), every);
}

/// What the model of `kind` says of each holder at `now`, to the bit, as an ask has it, and
/// what one made at once of every reading there is says.
fn kept_and_made(world: &World, kind: &Kind, now: i64) -> (Vec<String>, Vec<String>) {
    let zone = Zone::utc();
    let kinds = lock(&world.foresight.shared.kinds);
    let model = kinds[&kind.name].model.as_deref().unwrap();
    let series = model.series();
    let mut ahead = None;
    let kept = model.history.as_ref().unwrap();
    let history = as_of(kept, &mut ahead, &series, &zone, UtcMs(now)).unwrap();
    let kept = (0..series.len())
        .map(|asked| format!("{:?}", history.forecast(&series, asked, &zone, UtcMs(now))))
        .collect();
    drop(kinds);
    let readings = lock(&world.readings);
    let all: Vec<Series> = kind
        .accounts
        .iter()
        .filter_map(|it| Series::of(&readings[&it.limits[0]]))
        .collect();
    let made = (0..all.len())
        .map(|asked| {
            let others: Vec<Series> = all
                .iter()
                .enumerate()
                .filter(|(at, _)| *at != asked)
                .map(|(_, it)| it.clone())
                .collect();
            format!("{:?}", forecast(&all[asked], &others, &zone, UtcMs(now)))
        })
        .collect();
    (kept, made)
}

#[test]
fn what_is_kept_of_readings_makes_the_same_series() {
    let world = World::new();
    world.put("acme", history("acme", 40, OPEN, NOW - 2 * HOUR));
    world.add("acme", reading("acme", NOW - 45 * MINUTE, 50.0, OPEN));
    let acme = kind(&["acme"]);
    world.ask(&acme, 1, NOW);
    world.worked_out(&acme, 1);
    world.reads();
    // Of every kind of reading a series reads, heard in the last hour: one of no time, one of
    // no reset, one of no length, two at the same moment; and one read before that was
    // stored again as a better copy, at another moment of its minute.
    let mut undated = reading("acme", NOW - 50 * MINUTE, 55.0, OPEN);
    undated.undated = true;
    let mut no_reset = reading("acme", NOW - 40 * MINUTE, 20.0, OPEN);
    no_reset.resets = None;
    let mut no_length = reading("acme", NOW - 30 * MINUTE, 58.0, OPEN);
    no_length.length_ms = None;
    let twice = reading("acme", NOW - 20 * MINUTE, 60.0, OPEN);
    let copy = {
        let mut readings = lock(&world.readings);
        let all = readings.get_mut(&limit("acme")).unwrap();
        let last = all.iter().rposition(|it| it.at.0 >= NOW - LATE_MS).unwrap();
        let mut copy = all.remove(last);
        copy.at = UtcMs(copy.at.0 + 7);
        copy.amount = Amount::share(copy.amount.used_fraction().unwrap() + 0.005);
        copy
    };
    for one in [undated, no_reset, no_length, twice.clone(), twice, copy] {
        world.add("acme", one);
    }
    world.clock.set(UtcMs(NOW + MINUTE));
    world.ask(&acme, 2, NOW + MINUTE);
    world.until_done(&acme, 2);
    let reads = world.reads();
    assert!(
        reads.iter().all(|it| it.since == NOW - LATE_MS),
        "{reads:?}"
    );
    let (kept, made) = kept_and_made(&world, &acme, NOW + MINUTE);
    assert_eq!(kept, made);
    assert!(kept[0].starts_with("Some"), "{kept:?}");
    assert_eq!(world.built(), 1);
}

#[test]
fn an_account_new_to_a_kind_has_it_worked_out_again() {
    let world = World::new();
    world.put("acme", history("acme", 8, OPEN, NOW));
    let acme = kind(&["acme"]);
    assert_eq!(world.ask(&acme, 1, NOW), [BUILDING]);
    let alone = said(&world.worked_out(&acme, 1)[0]).clone();

    // Globex comes, with a history of its own: placed before acme.
    world.put("globex", history("globex", 6, OPEN, NOW));
    let both = kind(&["globex", "acme"]);
    let meanwhile = world.ask(&both, 2, NOW);
    assert_eq!(meanwhile, [BUILDING, Outlook::Said(alone)]);
    let outlooks = world.worked_out(&both, 2);
    assert!(
        outlooks.iter().all(|it| matches!(it, Outlook::Said(_))),
        "{outlooks:?}"
    );
    assert_eq!(world.built(), 2);
    let series = |account| Series::of(&lock(&world.readings)[&limit(account)]).unwrap();
    let with = forecast(
        &series("globex"),
        &[series("acme")],
        &Zone::utc(),
        UtcMs(NOW),
    );
    assert_eq!(said(&outlooks[0]).percent, with.unwrap().at_reset);

    // And one that goes is as one that has a window no more.
    let acme_again = kind(&["acme"]);
    world.ask(&acme_again, 3, NOW);
    world.until_done(&acme_again, 3);
    let outlooks = world.ask(&acme_again, 3, NOW);
    assert!(matches!(outlooks[0], Outlook::Said(_)), "{outlooks:?}");
    assert_eq!(world.built(), 3);
}

#[test]
fn a_clock_set_back_has_it_worked_out_again() {
    let world = World::new();
    world.put("acme", history("acme", 8, OPEN, NOW));
    let acme = kind(&["acme"]);
    world.ask(&acme, 1, NOW);
    world.worked_out(&acme, 1);
    // A little: the ask that read the clock before it was taken on.
    assert!(matches!(
        world.ask(&acme, 1, NOW - 1000)[0],
        Outlook::Said(_)
    ));
    let back = NOW - 2 * HOUR;
    world.clock.set(UtcMs(back));
    assert_eq!(world.ask(&acme, 1, back), [BUILDING]);
    world.told.recv_timeout(WAIT).unwrap();
    assert_eq!(world.built(), 2);
    assert_ne!(world.ask(&acme, 1, back), [BUILDING]);
}

#[test]
fn in_another_zone_it_is_worked_out_again() {
    let world = World::new();
    world.put("acme", history("acme", 8, OPEN, NOW));
    let acme = kind(&["acme"]);
    world.ask(&acme, 1, NOW);
    world.worked_out(&acme, 1);
    let asks = world.asks(&acme, NOW);
    let zone = Zone::fixed(-300);
    let at = |zone: &Zone| {
        world
            .foresight
            .at_reset(&acme, &asks, Revision(1), zone, UtcMs(NOW))
    };
    assert_eq!(at(&zone), [BUILDING]);
    world.told.recv_timeout(WAIT).unwrap();
    assert!(matches!(at(&zone)[0], Outlook::Said(_)));
    assert_eq!(world.built(), 2);
    // All of it is read again, as every window is looked at anew: what the history walked
    // past was forgotten.
    let reads = world.reads();
    assert!(
        reads.last().is_some_and(|it| it.since == i64::MIN),
        "{reads:?}"
    );
}

#[test]
fn nothing_is_said_where_too_little_is_known() {
    let world = World::new();
    // Only the window that is open, and no other account.
    world.put("acme", history("acme", 0, OPEN, NOW));
    let first = named("first", &["acme"]);
    world.ask(&first, 1, NOW);
    let outlooks = world.worked_out(&first, 1);
    assert_eq!(outlooks, [Outlook::Unsaid(Unsaid::FirstWindow)]);

    // Of which a twentieth is over.
    let just_begun = NOW + LENGTH - LENGTH / 20;
    let mut globex = history("globex", 6, just_begun, NOW);
    globex.push(reading("globex", NOW - 5 * MINUTE, 3.0, just_begun));
    world.put("globex", globex);
    // Its last window is over, and nothing was read since.
    world.put("initech", history("initech", 6, NOW - HOUR, NOW));
    // And of the last, nothing at all.
    let others = named("others", &["globex", "initech", "umbrella"]);
    let mut asks = world.asks(&others, NOW);
    asks[2].resets = Some(UtcMs(OPEN));
    assert_eq!(
        world.ask_of(&others, &asks, 1, NOW)[0],
        Outlook::Unsaid(Unsaid::Early)
    );
    world.told.recv_timeout(WAIT).unwrap();
    let outlooks = world.ask_of(&others, &asks, 1, NOW);
    assert_eq!(
        outlooks,
        [
            Outlook::Unsaid(Unsaid::Early),
            Outlook::Unsaid(Unsaid::NotRead),
            Outlook::Unsaid(Unsaid::NotRead),
        ]
    );
}

#[test]
fn nothing_is_said_under_what_is_used_now() {
    let world = World::new();
    world.put("acme", history("acme", 8, OPEN, NOW));
    let acme = kind(&["acme"]);
    world.ask(&acme, 1, NOW);
    let was = said(&world.worked_out(&acme, 1)[0]).clone();
    // `/v1/limits` believes more than the readings it went by, which are all there are.
    let mut asks = world.asks(&acme, NOW);
    asks[0].percent = was.percent + 5.0;
    let now = said(&world.ask_of(&acme, &asks, 1, NOW)[0]).clone();
    assert_eq!(now.percent, was.percent + 5.0);
    if let (Some((low, high)), Some((was_low, was_high))) = (now.range, was.range) {
        assert!(low >= was_low && high >= was_high && low <= high);
        assert!(low >= now.percent - 5.0 && high >= now.percent);
    }
    // Of readings it did not take in yet: it is being worked out.
    assert_eq!(world.ask_of(&acme, &asks, 2, NOW), [BUILDING]);
    world.told.recv_timeout(WAIT).unwrap();
}

#[test]
fn just_after_a_reset_it_is_building_until_the_new_window_is_read() {
    let world = World::new();
    // The last window ended 40 minutes ago, and nothing of the next was read yet.
    let ended = NOW - 40 * MINUTE;
    world.put("acme", history("acme", 8, ended, NOW));
    let acme = kind(&["acme"]);
    world.ask(&acme, 1, NOW);
    assert_eq!(
        world.worked_out(&acme, 1),
        [Outlook::Unsaid(Unsaid::NotRead)]
    );
    // Now it was: of what the forecast went by, no window is open.
    world.add(
        "acme",
        reading("acme", NOW - 5 * MINUTE, 6.0, ended + LENGTH),
    );
    assert_eq!(world.ask(&acme, 2, NOW), [BUILDING]);
    let outlooks = world.worked_out(&acme, 2);
    assert!(matches!(outlooks[0], Outlook::Said(_)), "{outlooks:?}");
}

#[test]
fn an_ask_after_a_long_while_hears_at_once_what_was_said_before() {
    let world = World::new();
    let over = 120 * DAY / LENGTH;
    world.put("acme", history("acme", over, OPEN, NOW));
    world.put("globex", history("globex", over, OPEN, NOW));
    let both = kind(&["acme", "globex"]);
    world.ask(&both, 1, NOW);
    let before = world.worked_out(&both, 1);

    // A week later, with nothing read since: the thread walks the week.
    let later = NOW + 7 * DAY;
    world.clock.set(UtcMs(later));
    let asks = world.asks(&both, NOW);
    let start = Instant::now();
    let meanwhile = world.ask_of(&both, &asks, 1, later);
    let took = start.elapsed();
    eprintln!("an ask a week later: {took:?}");
    assert!(took < Duration::from_millis(20), "{took:?}");
    // Nothing was read since: what was said is said again.
    assert_eq!(meanwhile, before);
    world.until(&both, |model| model.settled == settled_at(UtcMs(later)));
    // From then on nothing ends, as nothing is open: what was kept says at once, however long
    // after, what one made then would say of a window that nobody read.
    world.reads();
    let then = OPEN + 14 * DAY;
    world.clock.set(UtcMs(then));
    let mut asks = world.asks(&both, NOW);
    for ask in &mut asks {
        ask.resets = Some(UtcMs(then + HOUR));
    }
    let start = Instant::now();
    let not_read = Outlook::Unsaid(Unsaid::NotRead);
    assert_eq!(
        world.ask_of(&both, &asks, 1, then),
        [not_read.clone(), not_read]
    );
    assert!(
        start.elapsed() < Duration::from_millis(20),
        "{:?}",
        start.elapsed()
    );
    assert!(world.told.recv_timeout(Duration::from_millis(100)).is_err());
    assert!(world.reads().is_empty());
    assert_eq!(world.built(), 1);
}

#[test]
fn what_goes_wrong_is_failed_and_touches_nothing_else() {
    let world = World::new();
    world.put("acme", history("acme", 8, OPEN, NOW));
    world.put("globex", history("globex", 8, OPEN, NOW));
    let (acme, globex) = (named("a", &["acme"]), named("g", &["globex"]));
    lock(&world.broken).insert(limit("globex"));
    assert_eq!(world.ask(&globex, 1, NOW), [BUILDING]);
    // Who heard "building" is told that it is not.
    assert_eq!(
        world.worked_out(&globex, 1),
        [Outlook::Unsaid(Unsaid::Failed)]
    );
    assert_eq!(lock(&world.said).len(), 1, "{:?}", lock(&world.said));
    assert!(!lock(&world.said)[0].contains("globex"));
    // And nothing more is tried until its readings change.
    world.reads();
    assert_eq!(
        world.ask(&globex, 1, NOW),
        [Outlook::Unsaid(Unsaid::Failed)]
    );
    assert!(world.told.recv_timeout(Duration::from_millis(100)).is_err());
    // The thread is still there for the others.
    assert_eq!(world.ask(&acme, 1, NOW), [BUILDING]);
    assert!(matches!(world.worked_out(&acme, 1)[0], Outlook::Said(_)));
    assert!(world.reads().iter().all(|it| it.limit == limit("acme")));

    // Again once its readings changed, and said once more only where it goes wrong anew.
    world.ask(&globex, 2, NOW);
    world.told.recv_timeout(WAIT).unwrap();
    assert_eq!(
        world.ask(&globex, 2, NOW),
        [Outlook::Unsaid(Unsaid::Failed)]
    );
    assert_eq!(lock(&world.said).len(), 1);
    lock(&world.broken).clear();
    assert_eq!(world.ask(&globex, 3, NOW), [BUILDING]);
    assert!(matches!(world.worked_out(&globex, 3)[0], Outlook::Said(_)));
}

#[test]
fn what_cannot_be_read_keeps_what_there_was_and_is_read_again_in_full() {
    let world = World::new();
    world.put("acme", history("acme", 8, OPEN, NOW - 40 * MINUTE));
    let acme = kind(&["acme"]);
    world.ask(&acme, 1, NOW);
    world.worked_out(&acme, 1);
    world.reads();
    // A reading that was heard hours before it was stored, and a store that cannot be read.
    world.add("acme", reading("acme", NOW - 3 * HOUR, 30.0, OPEN));
    world.foresight.heard(UtcMs(NOW - 3 * HOUR));
    world.full.store(true, Atomic::Relaxed);
    let mut asks = world.asks(&acme, NOW);
    asks[0].percent = 99.0;
    assert_eq!(world.ask_of(&acme, &asks, 2, NOW), [BUILDING]);
    assert_eq!(
        world.worked_out(&acme, 2),
        [Outlook::Unsaid(Unsaid::Failed)]
    );
    assert_eq!(lock(&world.said).len(), 1);
    // What it had is kept, and what was heard of is not forgotten.
    let kinds = lock(&world.foresight.shared.kinds);
    assert!(
        kinds[&acme.name]
            .model
            .as_ref()
            .is_some_and(|it| it.of == Revision(1))
    );
    drop(kinds);
    world.full.store(false, Atomic::Relaxed);
    world.ask(&acme, 3, NOW);
    world.until_done(&acme, 3);
    let reads = world.reads();
    assert!(reads.iter().all(|it| it.since == i64::MIN), "{reads:?}");
}

#[test]
fn kinds_that_are_no_more_are_let_go() {
    let world = World::new();
    world.put("acme", history("acme", 8, OPEN, NOW));
    let (old, new) = (named("old", &["acme"]), named("new", &["acme"]));
    world.ask(&old, 1, NOW);
    world.worked_out(&old, 1);
    let one = world.foresight.bytes();
    world.ask(&new, 1, NOW);
    world.worked_out(&new, 1);
    let kinds = lock(&world.foresight.shared.kinds);
    let model = kinds["new"].model.as_ref().unwrap();
    // What it read is counted, beside what it goes by.
    assert!(one > model.history.as_ref().unwrap().bytes(), "{one}");
    drop(kinds);
    assert_eq!(world.foresight.bytes(), 2 * one);
    world.foresight.kinds_now(&["new"]);
    assert_eq!(world.foresight.bytes(), one);
    let kinds = lock(&world.foresight.shared.kinds);
    assert_eq!(kinds.keys().collect::<Vec<_>>(), ["new"]);
}

#[test]
fn a_rule_is_said_in_a_word() {
    assert_eq!(word("past + recent pace"), "past-recent-pace");
    assert_eq!(word("average pace"), "average-pace");
    assert_eq!(word("stays"), "stays");
}

/// A daemon's answers with the forecasts that `pacer daemon` has, of a store whose reads of
/// the limits panic while `broken` says so.
struct Daemon {
    store: Arc<MemoryStore>,
    keep: Keep,
    told: Receiver<()>,
    broken: Arc<AtomicBool>,
}

impl Daemon {
    fn new() -> Self {
        let store = MemoryStore::with_id(WriterId::new("w1"));
        let mut facts: Vec<Fact> = vec![];
        for (account, over) in [("acme", 8), ("globex", 6)] {
            facts.extend(
                history(account, over, OPEN, NOW)
                    .into_iter()
                    .map(Fact::Limit),
            );
        }
        let mut ledger = store.writer(WriterRole::Daemon).unwrap();
        let batch = Batch {
            facts,
            ..Batch::default()
        };
        ledger.apply(batch, &FlatRules::default()).unwrap();
        drop(ledger);
        let store = Arc::new(store);
        let (keep, (tell, told)) = (Keep::default(), sync_channel(10));
        let broken = Arc::new(AtomicBool::new(false));
        let (pages, wrong) = (Arc::clone(&store), Arc::clone(&broken));
        // Pages of a few, as a daemon reads years.
        let page = move |limit: &LimitId, time, _| {
            assert!(!wrong.load(Atomic::Relaxed), "as the test has it");
            Ok(pages.limit_page(limit, time, 7)?.value)
        };
        keep.forecast_with(Box::new(Foresight::new(
            Box::new(page),
            Arc::new(ManualClock::at(UtcMs(NOW))),
            Box::new(move || _ = tell.try_send(())),
            Box::new(|_| {}),
        )));
        Self {
            store,
            keep,
            told,
            broken,
        }
    }

    fn ask(&self, target: &str) -> Value {
        let names = crate::open::window_names();
        let answers = Answers {
            store: self.store.as_ref(),
            names: &names,
            keep: &self.keep,
            zone: &Zone::utc(),
            now: UtcMs(NOW),
            lag: None,
            online: &LimitsOnline::default(),
            said_again: &[],
            version: "0",
            switcher: &Switcher::default,
            logins: None,
        };
        let reply = pacer_daemon::reply(&answers, target).unwrap();
        assert_eq!(reply.status, 200, "{}", reply.body);
        serde_json::from_str(&reply.body).unwrap()
    }

    fn whys(&self) -> Vec<Value> {
        let answer = self.ask("/v1/limits/forecast");
        let rows = answer["forecasts"].as_array().unwrap().iter();
        rows.map(|it| it["why"].clone()).collect()
    }
}

/// What the daemon answers with the forecasts that `pacer daemon` has, from a store.
#[test]
fn the_route_answers_from_the_forecasts_of_a_store() {
    let daemon = Daemon::new();
    assert_eq!(daemon.whys(), [json!("building"), json!("building")]);
    daemon.told.recv_timeout(WAIT).unwrap();
    let answer = daemon.ask("/v1/limits/forecast");
    let forecasts = answer["forecasts"].as_array().unwrap();
    assert_eq!(forecasts.len(), 2);
    // In the order of `/v1/accounts`. A point where it missed less than the average pace on
    // the limit's own record, which differs from one account to the other here, and a word
    // why not where it did not.
    for (forecast, account) in forecasts.iter().zip(["globex", "acme"]) {
        assert_eq!(forecast["account"], account, "{answer}");
        assert_eq!(forecast["window"], "hours");
        assert_eq!(forecast["resetsAt"], "2026-03-07T14:30:00Z");
        assert_eq!(forecast["mayHit"], false, "{answer}");
        let Some(at_reset) = forecast["atResetPercent"].as_f64() else {
            assert_eq!(forecast["why"], "noBetterThanPace", "{answer}");
            assert!(forecast.get("rule").is_none(), "{answer}");
            continue;
        };
        assert!(at_reset >= 40.0, "{answer}");
        assert!(
            at_reset >= forecast["usedPercent"].as_f64().unwrap(),
            "{answer}"
        );
        assert!(forecast["rule"].is_string() && forecast.get("why").is_none());
    }
    let shown = forecasts
        .iter()
        .filter(|it| it["atResetPercent"].is_number());
    assert_eq!(shown.count(), 1, "{answer}");
    let globex = daemon.ask("/v1/limits/forecast?account=glob");
    assert_eq!(globex["forecasts"].as_array().unwrap().len(), 1);
    assert_eq!(globex["forecasts"][0], forecasts[0]);
}

#[test]
fn where_the_forecasts_go_wrong_the_rest_still_answers() {
    let daemon = Daemon::new();
    daemon.broken.store(true, Atomic::Relaxed);
    assert_eq!(daemon.whys(), [json!("building"), json!("building")]);
    daemon.told.recv_timeout(WAIT).unwrap();
    assert_eq!(daemon.whys(), [json!("failed"), json!("failed")]);
    for target in [
        "/v1/limits",
        "/v1/limits/cycles",
        "/v1/accounts",
        "/v1/snapshot",
    ] {
        daemon.ask(target);
    }
    let limits = daemon.ask("/v1/limits");
    assert!(
        limits["accounts"].as_array().unwrap().len() == 2,
        "{limits}"
    );
}

/// A kind taken on job by job, with readings that come late (within the hour), out of order,
/// two at one moment and one exactly at `settled`, says what a kind built once from the same
/// readings says.
#[test]
fn a_kind_taken_on_job_by_job_says_what_one_built_at_once_says() {
    let world = World::new();
    world.put("acme", history("acme", 30, OPEN, NOW - 40 * MINUTE));
    world.put("globex", history("globex", 20, OPEN, NOW - 40 * MINUTE));
    let both = kind(&["acme", "globex"]);
    world.ask(&both, 1, NOW);
    world.worked_out(&both, 1);
    let mut revision = 1;
    let mut step = |world: &World, now: i64, add: Vec<(&str, LimitReading)>, heard: Option<i64>| {
        for (account, reading) in add {
            world.add(account, reading);
        }
        if let Some(heard) = heard {
            world.foresight.heard(UtcMs(heard));
        }
        revision += 1;
        world.clock.set(UtcMs(now));
        world.ask(&both, revision, now);
        let asks = world.asks(&both, now);
        if asks.iter().all(|it| fixed(it, UtcMs(now)).is_some()) {
            return revision;
        }
        world.until_done(&both, revision);
        // The ask after the job walks the kept history to now.
        world.ask(&both, revision, now);
        revision
    };
    // Late within the hour, before the history was walked to.
    let late = NOW - 50 * MINUTE;
    let mut last;
    step(
        &world,
        NOW + MINUTE,
        vec![("acme", reading("acme", late, 41.0, OPEN))],
        Some(late),
    );
    // Exactly at what the last job settled.
    let settled = NOW + MINUTE - LATE_MS;
    step(
        &world,
        NOW + 2 * MINUTE,
        vec![("globex", reading("globex", settled, 39.0, OPEN))],
        Some(settled),
    );
    // Two at one moment.
    let twice = NOW + MINUTE;
    last = step(
        &world,
        NOW + 3 * MINUTE,
        vec![
            ("acme", reading("acme", twice, 50.0, OPEN)),
            ("acme", reading("acme", twice, 52.0, OPEN)),
        ],
        Some(twice),
    );
    // Then on through the end of the open window and well into the next, every 20 minutes,
    // each reading heard ten minutes before it is stored, after the ask that walked past it.
    let mut now = NOW + 3 * MINUTE;
    let mut level = 52.0;
    while now < OPEN + 2 * LENGTH + LENGTH / 2 {
        now += 20 * MINUTE;
        let resets = if now - 10 * MINUTE < OPEN {
            OPEN
        } else {
            OPEN + LENGTH * ((now - 10 * MINUTE - OPEN) / LENGTH + 1)
        };
        level = if resets == OPEN {
            (level + 2.0f64).min(95.0)
        } else {
            3.0 + ((now - (resets - LENGTH)) / MINUTE) as f64 / 8.0
        };
        let at = now - 10 * MINUTE;
        world.clock.set(UtcMs(now));
        // The ask first: it walks on without the reading that is still to come.
        let rev = last;
        world.ask(&both, rev, now);
        last = step(
            &world,
            now,
            vec![
                ("acme", reading("acme", at, level, resets)),
                ("globex", reading("globex", at + 7, level / 2.0, resets)),
            ],
            Some(at),
        );
    }
    let kept = world.ask(&both, last, now);
    assert!(world.built() <= 2, "built {} times", world.built());

    // The same readings, in one go.
    let fresh = World::new();
    for account in ["acme", "globex"] {
        let mut all = lock(&world.readings)[&limit(account)].clone();
        all.sort_by_key(|it| it.at);
        fresh.put(account, all);
    }
    fresh.clock.set(UtcMs(now));
    fresh.ask(&both, 1, now);
    fresh.told.recv_timeout(WAIT).unwrap();
    let once = fresh.ask(&both, 1, now);
    assert_eq!(kept, once);
}

#[test]
fn a_copy_stored_later_in_the_minute_before_the_hour_is_read_once() {
    let world = World::new();
    world.put("acme", history("acme", 10, OPEN, NOW - 2 * HOUR));
    let acme = kind(&["acme"]);
    // Halfway through a minute: what is read again begins with that minute.
    let now = NOW + 30_000;
    world.clock.set(UtcMs(now));
    let early = reading("acme", NOW - LATE_MS + 10_000, 66.0, OPEN);
    world.add("acme", early.clone());
    world.ask(&acme, 1, now);
    world.told.recv_timeout(WAIT).unwrap();
    world.reads();
    // A better copy of it later in its minute takes its place in the store, as one that came
    // later in a minute does.
    let mut copy = early;
    copy.at = UtcMs(NOW - LATE_MS + 40_000);
    copy.amount = Amount::share(0.645);
    {
        let mut readings = lock(&world.readings);
        let all = readings.get_mut(&limit("acme")).unwrap();
        all.retain(|it| it.at.0 != NOW - LATE_MS + 10_000);
        all.push(copy);
    }
    world.ask(&acme, 2, now);
    world.until_done(&acme, 2);
    // The copy is in the series, and what it took the place of is no longer, as in one made
    // of what the store has now.
    let (kept, made) = kept_and_made(&world, &acme, now);
    assert_eq!(kept, made);
    let reads = world.reads();
    assert!(
        reads.iter().all(|it| it.since == NOW - LATE_MS),
        "{reads:?}"
    );
}

#[test]
#[allow(clippy::panic)]
fn what_the_forecasts_catch_is_known_while_they_do_and_not_after() {
    assert_eq!(catching(), None);
    assert_eq!(
        caught(Catching::Work, catching).unwrap(),
        Some(Catching::Work)
    );
    // One inside the other, and the outer one again after the inner.
    let both = caught(Catching::Ask, || {
        let inner = caught(Catching::Work, catching).unwrap();
        (inner, catching())
    });
    assert_eq!(both.unwrap(), (Some(Catching::Work), Some(Catching::Ask)));
    // After a panic too.
    assert!(caught(Catching::Work, || panic!("a mistake of ours")).is_err());
    assert_eq!(catching(), None);
}

/// The same throws for the same seed.
struct Dice(u64);

impl Dice {
    #[allow(clippy::cast_precision_loss)]
    fn next(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 11) as f64 / (1_u64 << 53) as f64
    }
}

/// `windows` windows `length` long from `from` on, read every 20 minutes up to `until`: some
/// busy, some quiet, in whole percents, the moment of reset said a few milliseconds differently
/// each time. And now and then an answer that came late and says no time, a limit given back
/// early, and a window that began before the one before it was due to end.
#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
fn eventful(account: &str, seed: u64, from: i64, length: i64, until: i64) -> Vec<LimitReading> {
    let every = 20 * MINUTE;
    let mut dice = Dice(seed);
    let (mut out, mut start, mut nth) = (vec![], from, 0);
    while start <= until {
        let resets = start + length;
        let busy = dice.next();
        let (falls, early) = (nth % 7 == 3, nth % 9 == 5);
        let ends = if early {
            start + length * 7 / 10
        } else {
            resets
        };
        let mut level: f64 = 0.0;
        let mut at = start + (dice.next() * every as f64) as i64;
        while at < ends && at <= until {
            if dice.next() < busy {
                level += dice.next() * 6.0;
            }
            if falls && at >= start + length * 6 / 10 {
                level = 1.0;
            }
            let jitter = (dice.next() * 1_000.0) as i64 - 500;
            let percent = level.min(100.0).round();
            let mut one = reading(account, at, percent, resets + jitter);
            one.length_ms = Some(length);
            out.push(one);
            if dice.next() < 0.1 {
                let mut late = reading(account, at + MINUTE, percent + 3.0, resets);
                (late.undated, late.resets, late.length_ms) = (true, None, Some(length));
                out.push(late);
            }
            at += every;
        }
        (start, nth) = (ends, nth + 1);
    }
    out
}

/// A second limit that is the same one of `account`, as a source that numbers it has it.
fn numbered(account: &str) -> LimitId {
    LimitId {
        window: pacer_domain::WindowId::new("hours-2"),
        ..limit(account)
    }
}

/// Six accounts of one kind, each read differently, as far as `until`: one from the beginning,
/// with a reading from a clock that is ahead; one that came halfway, read by two sources that
/// name the limit differently; one heard only in the last hour; one whose readings said no
/// length for months, so that nothing could be placed; one of a limit that never resets; and
/// one with no readings at all.
fn six_ways(world: &World, until: i64) -> Kind {
    let from = NOW - 60 * LENGTH;
    let mut acme = eventful("acme", 1, from, LENGTH, until);
    acme.push(reading("acme", NOW + 2 * HOUR, 99.0, OPEN + LENGTH));
    world.put("acme", acme);
    let globex = eventful("globex", 2, NOW - 25 * LENGTH + 17 * MINUTE, LENGTH, until);
    let (by_name, other): (Vec<_>, Vec<_>) = globex
        .into_iter()
        .enumerate()
        .partition(|(nth, _)| nth % 3 != 0);
    world.put("globex", by_name.into_iter().map(|(_, it)| it).collect());
    let other = other.into_iter().map(|(_, it)| LimitReading {
        window: pacer_domain::WindowId::new("hours-2"),
        ..it
    });
    lock(&world.readings).insert(numbered("globex"), other.collect());
    world.put(
        "initech",
        eventful("initech", 3, NOW - 40 * MINUTE, LENGTH, until),
    );
    let mut umbrella = eventful("umbrella", 4, from + 7 * HOUR, LENGTH, until);
    for one in umbrella.iter_mut().filter(|it| it.at.0 < NOW - 20 * LENGTH) {
        one.length_ms = None;
    }
    world.put("umbrella", umbrella);
    let mut hooli = eventful("hooli", 5, from, LENGTH, until);
    for one in &mut hooli {
        one.kind = pacer_domain::WindowKind::Continuous;
    }
    world.put("hooli", hooli);
    let mut kind = named(
        "six ways",
        &["hooli", "globex", "acme", "nobody", "umbrella", "initech"],
    );
    kind.accounts[1].limits.push(numbered("globex"));
    kind
}

/// What a kind is, worked out at once: every reading of each holder read in one go, and a
/// history made of all of them to the moment before what can still come late.
fn one_read(world: &World, kind: &Kind, zone: &Zone, now: UtcMs) -> Whole {
    let last = settled_at(now) - 1;
    let readings = lock(&world.readings);
    let mut series: Vec<Option<Series>> = kind
        .accounts
        .iter()
        .map(|holder| {
            let all = holder
                .limits
                .iter()
                .filter_map(|it| readings.get(it))
                .flatten();
            Series::of_keeping(all, UtcMs(last))
        })
        .collect();
    drop(readings);
    let refs: Vec<&Series> = series.iter().flatten().collect();
    let longest = refs.iter().max_by_key(|one| one.last_heard());
    let besides = besides_of(kind, &series);
    let history =
        longest.map(|one| History::new_with(&refs, one.length_ms(), zone, UtcMs(last), &besides));
    drop(refs);
    if history.is_some() {
        for one in series.iter_mut().flatten() {
            one.forget(UtcMs(last));
        }
    }
    Whole { series, history }
}

/// Whose each of `series` is, of the holders of `kind` that have one, as a history of them is
/// told.
fn besides_of(kind: &Kind, series: &[Option<Series>]) -> Besides {
    let have = series.iter().map(Option::is_some);
    Besides {
        accounts: accounts_of(&job(kind, &Zone::utc()), have),
        ..Besides::default()
    }
}

/// `kind` read a page of `most` at a time, as the forecasts thread reads it.
fn read_paged(world: &World, kind: &Kind, zone: &Zone, now: UtcMs) -> Whole {
    let foreign = Arc::default();
    paged(
        &world.foresight.shared,
        &job(kind, zone),
        settled_at(now),
        &foreign,
    )
    .unwrap()
}

fn job(kind: &Kind, zone: &Zone) -> Job {
    Job {
        kind: kind.clone(),
        of: Revision(1),
        zone: zone.clone(),
        again: false,
    }
}

/// What `history` says of each of `series` at `at`, a copy of it taken on to then.
fn said_of(history: &History, series: &[&Series], zone: &Zone, at: UtcMs) -> Vec<String> {
    let mut history = history.clone();
    assert!(history.update(series, zone, at));
    let said = (0..series.len()).map(|asked| history.forecast(series, asked, zone, at));
    said.map(|it| format!("{it:?}")).collect()
}

/// That two are the same to the bit: the series and the history, and what each answers of each
/// limit at `now` and a little later.
fn same_to_the_bit(paged: &Whole, once: &Whole, zone: &Zone, now: UtcMs, what: &str) {
    assert_eq!(
        format!("{:?}", paged.series),
        format!("{:?}", once.series),
        "{what}"
    );
    assert!(paged.history == once.history, "{what}");
    let (Some(history), Some(again)) = (&paged.history, &once.history) else {
        assert!(paged.history.is_none() && once.history.is_none(), "{what}");
        return;
    };
    let refs: Vec<&Series> = paged.series.iter().flatten().collect();
    let mut said = 0;
    for later in [0, MINUTE, 40 * MINUTE] {
        let at = UtcMs(now.0 + later);
        let one = said_of(history, &refs, zone, at);
        assert_eq!(one, said_of(again, &refs, zone, at), "{what}");
        said += one.iter().filter(|it| it.starts_with("Some")).count();
    }
    assert!(said > 0, "{what}: nothing said");
}

/// Read a page of one reading at a time, or of a few, or all at once: the same series and the
/// same history, to the bit, as one read of everything. Pages end in the middle of windows,
/// of one limit of a holder before another, at readings that came late and say no time, and
/// one account's series begins pages after the others'.
#[test]
fn read_a_page_at_a_time_it_is_what_one_read_of_everything_is() {
    let zone = Zone::fixed(-300);
    let once = {
        let world = World::new();
        let kind = six_ways(&world, NOW);
        let once = one_read(&world, &kind, &zone, UtcMs(NOW));
        let shape: Vec<bool> = once.series.iter().map(Option::is_some).collect();
        assert_eq!(shape, [false, true, true, false, true, true]);
        once
    };
    for most in [1, 3, 17, 200, usize::MAX] {
        let world = World::new();
        let world = World {
            foresight: world.foresight.paged_by(most),
            ..world
        };
        let kind = six_ways(&world, NOW);
        let paged = read_paged(&world, &kind, &zone, UtcMs(NOW));
        same_to_the_bit(
            &paged,
            &once,
            &zone,
            UtcMs(NOW),
            &format!("pages of {most}"),
        );
        let reads = world.reads();
        let pages = reads.iter().filter(|it| it.limit == limit("acme")).count();
        assert!(most == usize::MAX || pages > 1, "{most}: {pages}");
        assert!(
            reads.iter().all(|it| it.gave <= most.saturating_add(1)),
            "{reads:?}"
        );
    }
}
/// What `whole` is kept as, as the thread kept it at `now`.
fn model_of(whole: &Whole, kind: &Kind, zone: &Zone, now: UtcMs) -> Box<Model> {
    Box::new(Model {
        holders: kind.accounts.clone(),
        of: Revision(1),
        zone: zone.clone(),
        series: whole.series.clone(),
        history: whole.history.clone(),
        settled: settled_at(now),
        besides_of: zone.day_of(now).0,
        ahead: None,
    })
}

/// Taken on a page at a time from where it settled, a kind kept from before is what one read
/// of everything is, to the bit, with pages of any size. A reading stored late before then, or
/// an account heard of since, has all of it read again.
#[test]
fn a_kind_kept_from_before_is_taken_on_as_with_one_read() {
    let zone = Zone::fixed(-300);
    let earliest = |world: &World| {
        let first = lock(&world.readings)
            .values()
            .flatten()
            .map(|it| it.at.0)
            .min();
        first.unwrap()
    };
    // Since when, what was stored late, and whether it is taken on.
    let cases: [(i64, bool, bool); 3] = [
        (NOW - 20 * MINUTE, false, true),
        (NOW - 20 * MINUTE, true, false),
        (NOW - 5 * HOUR, false, false),
    ];
    for (then, late, taken_on) in cases {
        let what = format!("since {}, late {late}", (NOW - then) / MINUTE);
        let before = World::new();
        let kind = six_ways(&before, then);
        let then = UtcMs(then);
        let old = one_read(&before, &kind, &zone, then);
        assert!(old.history.is_some(), "{what}");
        for most in [1, 5, 64, usize::MAX] {
            let world = World::new();
            let world = World {
                foresight: world.foresight.paged_by(most),
                ..world
            };
            assert_eq!(six_ways(&world, NOW).accounts, kind.accounts);
            let heard = if late {
                let at = earliest(&world) - 3 * HOUR;
                world.add("acme", reading("acme", at, 12.0, at + LENGTH / 2));
                at
            } else {
                i64::MAX
            };
            let (shared, job) = (&world.foresight.shared, job(&kind, &zone));
            let old = model_of(&old, &kind, &zone, then);
            let taken = take_in(shared, &job, Some(old), heard, UtcMs(NOW));
            let Ok(taken) = taken else {
                panic!("{what}: not read");
            };
            assert_eq!(world.built(), usize::from(!taken_on), "{what}");
            let reads = world.reads();
            let from_the_beginning = reads.iter().any(|it| it.since == i64::MIN);
            assert_eq!(from_the_beginning, !taken_on, "{what}: {reads:?}");
            let taken = Whole {
                series: taken.series,
                history: taken.history,
            };
            let once = one_read(&world, &kind, &zone, UtcMs(NOW));
            let what = format!("{what}, pages of {most}");
            same_to_the_bit(&taken, &once, &zone, UtcMs(NOW), &what);
        }
    }
}

/// What was spent is read with all of a kind's readings, and again only on another day: the
/// forecasts go by it of the days before a moment's.
#[test]
fn what_was_spent_is_read_again_once_a_day() {
    let zone = Zone::fixed(-300);
    assert_eq!(zone.day_of(UtcMs(NOW)), zone.day_of(UtcMs(NOW + MINUTE)));
    let asked = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&asked);
    let spending = move |accounts: &[Option<AccountId>]| {
        count.fetch_add(1, Atomic::Relaxed);
        Ok(Spend::new(
            accounts.iter().flatten().map(|it| (it.clone(), vec![])),
        ))
    };
    let world = World::new();
    let world = World {
        foresight: world.foresight.spending(Box::new(spending)),
        ..world
    };
    let kind = six_ways(&world, NOW);
    let (shared, job) = (&world.foresight.shared, job(&kind, &zone));
    let times = |at: i64, model| take_in(shared, &job, model, i64::MAX, UtcMs(at)).ok();
    let made = times(NOW, None).unwrap();
    assert_eq!(asked.load(Atomic::Relaxed), 1);
    let later = times(NOW + MINUTE, Some(made)).unwrap();
    assert_eq!((asked.load(Atomic::Relaxed), world.built()), (1, 1));
    times(NOW + DAY, Some(later)).unwrap();
    assert_eq!(asked.load(Atomic::Relaxed), 2);
}

/// What rules worked out elsewhere said is of accounts: the history keeps it when it is taken
/// on, when it is told again what was spent, and when all of it is read again.
#[test]
fn what_was_handed_in_stays_as_the_history_is_taken_on_and_read_again() {
    let zone = Zone::fixed(-300);
    let spending = |accounts: &[Option<AccountId>]| {
        Ok(Spend::new(
            accounts.iter().flatten().map(|it| (it.clone(), vec![])),
        ))
    };
    let world = World::new();
    let world = World {
        foresight: world.foresight.spending(Box::new(spending)),
        ..world
    };
    let kind = six_ways(&world, NOW);
    let shared = &world.foresight.shared;
    let mut handed = Foreign::of(&[Rule::PastScaled]);
    let acme = limit("acme").account.unwrap();
    let value = pacer_forecast::Value {
        percent: 42.0,
        version: 1,
        weights: None,
    };
    handed.add_live(Rule::PastScaled, &acme, UtcMs(OPEN), UtcMs(NOW), value);
    let handed = Arc::new(handed);
    let whole = paged(shared, &job(&kind, &zone), settled_at(UtcMs(NOW)), &handed).unwrap();
    let kept = |model: &Model| model.history.as_ref().map(|it| it.foreign().clone());
    let made = model_of(&whole, &kind, &zone, UtcMs(NOW));
    assert_eq!(kept(&made), Some(handed.clone()));
    let times = |job: &Job, at: i64, model| take_in(shared, job, Some(model), i64::MAX, UtcMs(at));
    // Taken on, on the same day and the next.
    let later = times(&job(&kind, &zone), NOW + MINUTE, made).ok().unwrap();
    assert_eq!(kept(&later), Some(handed.clone()));
    let next_day = times(&job(&kind, &zone), NOW + DAY, later).ok().unwrap();
    assert_eq!(world.built(), 0);
    assert_eq!(kept(&next_day), Some(handed.clone()));
    // Read again.
    let again = Job {
        again: true,
        ..job(&kind, &zone)
    };
    let anew = times(&again, NOW + DAY + MINUTE, next_day).ok().unwrap();
    assert_eq!(world.built(), 1);
    assert_eq!(kept(&anew), Some(handed));
}

/// Windows that were twice as long for months: the history is of the length heard last, which
/// only all of it read says, so the first pages, of the old length, have it read again.
#[test]
fn a_length_that_changed_has_it_read_again_of_the_one_heard_last() {
    let zone = Zone::fixed(60);
    let changed = NOW - 30 * LENGTH;
    let put = |world: &World| {
        let mut acme = eventful("acme", 7, NOW - 50 * LENGTH, 2 * LENGTH, changed - 1);
        acme.extend(eventful("acme", 8, changed, LENGTH, NOW));
        world.put("acme", acme);
        // Of the old length still, and heard last but for the hour before now.
        world.put(
            "globex",
            eventful("globex", 9, NOW - 48 * LENGTH, 2 * LENGTH, NOW - HOUR),
        );
        named("changed", &["acme", "globex"])
    };
    let once = {
        let world = World::new();
        let kind = put(&world);
        one_read(&world, &kind, &zone, UtcMs(NOW))
    };
    let refs: Vec<&Series> = once.series.iter().flatten().collect();
    let lengths: Vec<i64> = refs.iter().map(|it| it.length_ms()).collect();
    assert_eq!(lengths, [LENGTH, 2 * LENGTH]);
    for (most, again) in [(2, true), (usize::MAX, false)] {
        let world = World::new();
        let world = World {
            foresight: world.foresight.paged_by(most),
            ..world
        };
        let kind = put(&world);
        let paged = read_paged(&world, &kind, &zone, UtcMs(NOW));
        same_to_the_bit(
            &paged,
            &once,
            &zone,
            UtcMs(NOW),
            &format!("pages of {most}"),
        );
        let reads = world.reads();
        let first = reads
            .iter()
            .filter(|it| it.since == i64::MIN && it.limit == limit("acme"));
        assert_eq!(first.count(), if again { 2 } else { 1 }, "{most}");
    }
}

/// For whoever weighs what a kind of limit takes: `cargo test --release -p pacer --bin pacer
/// two_years_of_a_reading_a_minute -- --ignored --nocapture`. Six accounts that read a 5-hour
/// limit every minute for two years, the moment of its reset said a few milliseconds
/// differently each time, as servers do. Made when they are read: two years of them are half
/// a gigabyte for each account, and while they are read the process takes a few gigabytes.
/// What the allocator keeps of them once they are let go is in its footprint for a while,
/// which the first line shows apart.
#[test]
#[ignore = "a measure, not a test"]
fn two_years_of_a_reading_a_minute() {
    use std::sync::atomic::{AtomicI64, AtomicU64};

    use pacer_platform_native::process::memory;

    const ACCOUNTS: usize = 6;
    let first = (NOW - 2 * 365 * DAY).div_euclid(LENGTH) * LENGTH;
    let names: Vec<String> = (0..ACCOUNTS).map(|it| format!("acme-{it}")).collect();
    let templates: Vec<LimitReading> = names.iter().map(|it| reading(it, 0, 0.0, 1)).collect();
    let limits: Vec<LimitId> = templates.iter().map(LimitReading::limit).collect();
    // Where each account stands at `at`, and when that window resets.
    #[allow(clippy::cast_precision_loss)]
    let said = move |account: usize, at: i64| -> (f64, i64) {
        let nth = (at - first).div_euclid(LENGTH);
        let into = (at - first).rem_euclid(LENGTH) as f64 / LENGTH as f64;
        let top = 30 + (nth * 37 + account as i64 * 11) % 70;
        let jitter = (at / MINUTE * 7919) % 1000;
        (
            (top as f64 * into).floor(),
            first + (nth + 1) * LENGTH + jitter,
        )
    };
    let newest = Arc::new(AtomicI64::new(NOW));
    let make = {
        let (templates, limits, newest) = (templates.clone(), limits.clone(), Arc::clone(&newest));
        move |limit: &LimitId, time: Range<UtcMs>, most: usize| -> StoreResult<Readings> {
            let mut page = Readings::default();
            let Some(account) = limits.iter().position(|it| it == limit) else {
                return Ok(page);
            };
            let offset = account as i64 * 7_000;
            let from = (time.start.0.max(first) - first).div_euclid(MINUTE);
            let until = newest.load(Atomic::Relaxed).min(time.end.0 - 1);
            let mut nth = from;
            loop {
                let at = first + nth * MINUTE + offset;
                if at > until {
                    break;
                }
                if at >= time.start.0 {
                    // One a minute: a page ends where the next minute begins.
                    if page.readings.len() >= most {
                        page.more_from = Some(UtcMs(at.div_euclid(MINUTE) * MINUTE));
                        break;
                    }
                    let (percent, resets) = said(account, at);
                    let mut one = templates[account].clone();
                    one.at = UtcMs(at);
                    one.amount = Amount::share(percent / 100.0);
                    one.resets = Some(UtcMs(resets));
                    page.readings.push(one);
                }
                nth += 1;
            }
            Ok(page)
        }
    };
    let make = Arc::new(make);
    let page = {
        let make = Arc::clone(&make);
        move |limit: &LimitId, time, most| make(limit, time, most)
    };
    let clock = Arc::new(ManualClock::at(UtcMs(NOW)));
    let (tell, told) = sync_channel(100);
    let foresight = Foresight::new(
        Box::new(page),
        Arc::clone(&clock) as Arc<dyn Clock>,
        Box::new(move || _ = tell.try_send(())),
        Box::new(|_| {}),
    )
    .restless();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let all = kind(&refs);
    let asks = |now: i64| -> Vec<Ask> {
        (0..ACCOUNTS)
            .map(|holder| {
                let (percent, resets) = said(holder, now.min(newest.load(Atomic::Relaxed)));
                Ask {
                    holder,
                    percent,
                    resets: Some(UtcMs(resets)),
                    length_ms: LENGTH,
                }
            })
            .collect()
    };
    let ask = |revision: u64, now: i64| {
        let zone = Zone::utc();
        let watch = Instant::now();
        let said = foresight.at_reset(&all, &asks(now), Revision(revision), &zone, UtcMs(now));
        (watch.elapsed(), said)
    };
    let until = |is_done: &dyn Fn(&Kept) -> bool| {
        let start = Instant::now();
        loop {
            let kinds = lock(&foresight.shared.kinds);
            if kinds.get(&all.name).is_some_and(is_done) {
                return start.elapsed();
            }
            drop(kinds);
            assert!(start.elapsed() < Duration::from_secs(900), "never done");
            thread::sleep(Duration::from_millis(1));
        }
    };
    // The most this process took meanwhile, in megabytes.
    let most = Arc::new(AtomicU64::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let sampler = {
        let (most, stop) = (Arc::clone(&most), Arc::clone(&stop));
        thread::spawn(move || {
            while !stop.load(Atomic::Relaxed) {
                if let Some((now, _)) = memory() {
                    most.fetch_max(now, Atomic::Relaxed);
                }
                thread::sleep(Duration::from_millis(2));
            }
        })
    };
    let footprint = || memory().unwrap().0;
    let from = |most: &AtomicU64| most.store(footprint(), Atomic::Relaxed);
    let base = footprint();
    from(&most);
    let watch = Instant::now();
    let (_, said) = ask(1, NOW);
    assert!(said.iter().all(|it| *it == BUILDING), "{said:?}");
    told.recv_timeout(Duration::from_secs(900)).unwrap();
    until(&|kept| kept.model.as_ref().is_some_and(|it| it.of == Revision(1)));
    let built = watch.elapsed();
    let built_most = most.load(Atomic::Relaxed);
    let kept_mb = footprint();
    let bytes = foresight.bytes();
    let mut times: Vec<Duration> = (0..50).map(|_| ask(1, NOW).0).collect();
    times.sort();
    let (kept_ask, said) = (times[25], ask(1, NOW).1);
    assert!(
        said.iter().all(|it| matches!(it, Outlook::Said(_))),
        "{said:?}"
    );

    // One more reading of each, a minute later.
    newest.store(NOW + MINUTE, Atomic::Relaxed);
    clock.set(UtcMs(NOW + MINUTE));
    let before_job = footprint();
    from(&most);
    let (first_ask, _) = ask(2, NOW + MINUTE);
    let job =
        until(&|kept| !kept.away && kept.model.as_ref().is_some_and(|it| it.of == Revision(2)));
    let job_most = most.load(Atomic::Relaxed);

    // Three hours later, with nothing read since: what was said is said, the thread walks.
    let later = NOW + 3 * HOUR;
    clock.set(UtcMs(later));
    let (gap_ask, _) = ask(2, later);
    let walked = until(&|kept| {
        !kept.away
            && kept
                .model
                .as_ref()
                .is_some_and(|it| it.settled == settled_at(UtcMs(later)))
    });
    // A window ended since the hour before: the ask takes a copy on to it, and the asks after
    // take that on.
    let (clone_ask, said) = ask(2, later);
    assert!(said.iter().all(|it| *it != BUILDING), "{said:?}");
    let (cached_ask, _) = ask(2, later);
    clock.set(UtcMs(later + MINUTE));
    let (minute_ask, _) = ask(2, later + MINUTE);
    let with_ahead = foresight.bytes();
    let (ahead, history) = {
        let kinds = lock(&foresight.shared.kinds);
        let model = kinds[&all.name].model.as_deref().unwrap();
        let ahead = model.ahead.as_ref().map(History::bytes);
        (ahead, model.history.as_ref().map(History::bytes))
    };
    assert!(ahead.is_some(), "no copy was taken");

    // All of it read again, and an ask meanwhile.
    foresight.heard(UtcMs(i64::MIN));
    from(&most);
    let (queued, _) = ask(3, later);
    until(&|kept| kept.away);
    let (building_ask, said) = ask(3, later);
    let again =
        until(&|kept| !kept.away && kept.model.as_ref().is_some_and(|it| it.of == Revision(3)));
    let again_most = most.load(Atomic::Relaxed);
    let with_it = footprint();
    drop(foresight);
    thread::sleep(Duration::from_millis(200));
    let without = footprint();
    // What reading all of each account at once takes, one after the other, as a store gives it:
    // last, as what the allocator keeps of it would hide what the forecasts took.
    from(&most);
    let watch = Instant::now();
    let mut count = 0;
    for limit in &limits {
        let one = make(limit, UtcMs(i64::MIN)..UtcMs(i64::MAX), usize::MAX)
            .unwrap()
            .readings;
        count = one.len();
        drop(one);
    }
    let read_took = watch.elapsed() / ACCOUNTS as u32;
    thread::sleep(Duration::from_millis(20));
    let (read_most, after_read) = (most.load(Atomic::Relaxed), footprint());
    stop.store(true, Atomic::Relaxed);
    sampler.join().unwrap();
    println!(
        "{ACCOUNTS} accounts, two years of a reading a minute: built in {built:?}, at most \
         {built_most} MB meanwhile (from {base} MB); then {kept_mb} MB, {} kB by bytes(); an \
         ask of what is kept: {kept_ask:?}\n\
         one more reading each: the ask {first_ask:?}, the job {job:?}, at most {job_most} MB \
         meanwhile (from {before_job} MB)\n\
         after three hours: the ask {gap_ask:?}, the thread walked them in {walked:?}; \
         past a window's end, the ask that copies {clone_ask:?}, the next {cached_ask:?}, a \
         minute later {minute_ask:?}; {} kB by bytes() with the copy (history {} kB, copy {} \
         kB)\n\
         all read again: the ask that queued it {queued:?}, an ask meanwhile {building_ask:?} \
         ({:?}), done in {again:?}, at most {again_most} MB meanwhile\n\
         {with_it} MB, and {without} MB once it is gone\n\
         then all of each account read at once, one after the other, {count} readings each: \
         {read_took:?} each, at most {read_most} MB meanwhile, then {after_read} MB",
        bytes / 1000,
        with_ahead / 1000,
        history.unwrap_or(0) / 1000,
        ahead.unwrap_or(0) / 1000,
        said.first()
    );
}

/// What one worked out at `now` from the readings that `world` has says of `kind`: a forecaster
/// of its own, which reads them all at once.
fn once(world: &World, kind: &Kind, asks: &[Ask], now: i64) -> Vec<Outlook> {
    let fresh = World::new();
    *lock(&fresh.readings) = lock(&world.readings).clone();
    fresh.clock.set(UtcMs(now));
    if fresh.ask_of(kind, asks, 1, now).contains(&BUILDING) {
        fresh.told.recv_timeout(WAIT).unwrap();
    }
    fresh.ask_of(kind, asks, 1, now)
}

impl World {
    /// What it says once the thread took in everything that `revision` has, and needs to do no
    /// more for an ask at `now`.
    fn current(&self, kind: &Kind, asks: &[Ask], revision: u64, now: i64) -> Vec<Outlook> {
        // Where nothing is to be said, nothing is worked out.
        if asks.iter().all(|it| fixed(it, UtcMs(now)).is_some()) {
            return self.ask_of(kind, asks, revision, now);
        }
        let shared = &self.foresight.shared;
        self.until(kind, |model| {
            model.of == Revision(revision)
                && shared.late_of(&kind.name) >= model.settled
                && model.answers_at(UtcMs(now))
        });
        self.ask_of(kind, asks, revision, now)
    }
}

/// Readings stored anything from at once to 50 minutes after they were heard, and now and
/// then hours after, and asks at any time, some just before the one asked before: whatever was
/// asked before, every outlook is what one worked out at that moment from the readings stored by
/// then says, to the bit.
#[test]
#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
fn what_is_said_depends_on_the_readings_and_the_time_and_on_nothing_else() {
    let (mut compared, mut said, mut late) = (0, 0, 0);
    for seed in 1..=3 {
        let mut dice = Dice(seed);
        let world = World::new();
        world.put("acme", history("acme", 12, OPEN, NOW - 40 * MINUTE));
        world.put("globex", history("globex", 8, OPEN, NOW - 40 * MINUTE));
        let both = kind(&["acme", "globex"]);
        world.ask(&both, 1, NOW);
        world.worked_out(&both, 1);
        let until = OPEN + 4 * LENGTH;
        // What is to be stored, and when.
        let mut coming: Vec<(i64, &str, LimitReading)> = vec![];
        for (account, half) in [("acme", 1.0), ("globex", 0.5)] {
            let (mut at, mut level, mut busy, mut window) = (NOW - 35 * MINUTE, 30.0, 0.5, -1);
            while at < until {
                // Every one to twelve minutes, in whole percents.
                at += MINUTE + (dice.next() * 11.0 * MINUTE as f64) as i64;
                let nth = (at - OPEN).div_euclid(LENGTH);
                if nth != window {
                    (level, busy, window) = (0.0, dice.next(), nth);
                }
                if dice.next() < busy {
                    level = (level + dice.next() * 3.0 * half).min(100.0);
                }
                let resets = OPEN + LENGTH * (nth + 1);
                let delay = if dice.next() < 0.03 {
                    late += 1;
                    2 * HOUR + (dice.next() * HOUR as f64) as i64
                } else {
                    (dice.next() * 50.0 * MINUTE as f64) as i64
                };
                let one = reading(account, at, level.round(), resets);
                coming.push((at + delay, account, one));
            }
        }
        coming.sort_by_key(|it| it.0);
        let (mut now, mut revision, mut stored) = (NOW, 1, 0);
        while now < until {
            now += MINUTE + (dice.next() * 24.0 * MINUTE as f64) as i64;
            world.clock.set(UtcMs(now));
            // What came by now is stored, and told of as the daemon tells it.
            let due = coming[stored..].partition_point(|it| it.0 <= now);
            if due > 0 {
                let batch = &coming[stored..stored + due];
                for (_, account, one) in batch {
                    world.add(account, one.clone());
                }
                let heard = batch.iter().map(|it| it.2.at.0).min().unwrap();
                world.foresight.heard(UtcMs(heard));
                (revision, stored) = (revision + 1, stored + due);
            }
            // Asked now, and now and then a little before.
            let mut times = vec![now];
            if dice.next() < 0.3 {
                times.push(now - (dice.next() * 2.0 * MINUTE as f64) as i64);
            }
            for at in times {
                let asks = world.asks(&both, at);
                world.ask_of(&both, &asks, revision, at);
                let kept = world.current(&both, &asks, revision, at);
                let fresh = once(&world, &both, &asks, at);
                let what = format!("seed {seed}, {} min in", (at - NOW) / MINUTE);
                assert_eq!(kept, fresh, "{what}");
                compared += 1;
                said += kept
                    .iter()
                    .filter(|it| matches!(it, Outlook::Said(_)))
                    .count();
            }
        }
    }
    eprintln!(
        "{compared} asks the same as made at once, {said} forecasts said; {late} stored hours late"
    );
    assert!(
        compared > 100 && said > 2 * compared / 3,
        "{compared} {said}"
    );
    assert!(late > 0);
}

/// As the daemon has it while an agent works: a reading is stored, and the ask that comes with
/// its new revision answers from what the last job read before it queues the job that reads
/// the reading. Where a moment of the grid lies between the two, what is kept is still what one
/// made of everything would be, and so is what each says, now and in the windows after.
#[test]
fn an_ask_before_its_job_changes_nothing_of_what_is_kept() {
    let world = World::new();
    world.put("acme", history("acme", 30, OPEN, NOW - 40 * MINUTE));
    world.put("globex", history("globex", 20, OPEN, NOW - 40 * MINUTE));
    let both = kind(&["acme", "globex"]);
    world.ask(&both, 1, NOW);
    world.worked_out(&both, 1);
    let (mut revision, mut now, mut level) = (1, NOW, 50.0_f64);
    let zone = Zone::utc();
    // Every five minutes for twelve windows: a reading heard three minutes ago is stored, and
    // asked. The moments of the grid are at two and a half minutes past a multiple of five.
    let mut shown = 0;
    while now < OPEN + 12 * LENGTH {
        now += 5 * MINUTE;
        let at = now - 3 * MINUTE;
        let resets = OPEN + LENGTH * ((at - OPEN).div_euclid(LENGTH) + 1);
        #[allow(clippy::cast_precision_loss)]
        let rising = ((at - (resets - LENGTH)) / MINUTE) as f64 / 9.0;
        level = if resets == OPEN {
            (level + 0.7).min(95.0)
        } else {
            1.0 + rising
        };
        world.clock.set(UtcMs(now));
        // Nobody works in the last fifth of a window: its end is walked with all there is.
        if resets - at > LENGTH / 5 {
            world.add("acme", reading("acme", at, level.round(), resets));
            let half = (level / 2.0).round();
            world.add("globex", reading("globex", at + 7, half, resets));
            world.foresight.heard(UtcMs(at));
            revision += 1;
        }
        world.ask(&both, revision, now);
        let asks = world.asks(&both, now);
        if asks.iter().any(|it| fixed(it, UtcMs(now)).is_none()) {
            world.until_done(&both, revision);
        }
        // Now and then, what one made of everything at once says, against the kept one.
        if (now - NOW) % (3 * HOUR) == 25 * MINUTE {
            let kept = world.ask(&both, revision, now);
            let made = once(&world, &both, &asks, now);
            if kept != made {
                shown += 1;
                eprintln!(
                    "at {}: kept {kept:?}\n   once {made:?}",
                    (now - NOW) / MINUTE
                );
            }
        }
    }
    let (series, kept) = {
        let kinds = lock(&world.foresight.shared.kinds);
        let model = kinds[&both.name].model.as_deref().unwrap();
        (model.series.clone(), model.history.clone().unwrap())
    };
    let readings = lock(&world.readings);
    let all: Vec<Series> = both
        .accounts
        .iter()
        .filter_map(|it| Series::of(&readings[&it.limits[0]]))
        .collect();
    drop(readings);
    let refs: Vec<&Series> = all.iter().collect();
    let besides = besides_of(&both, &series);
    let made = History::new_with(&refs, LENGTH, &zone, kept.at(), &besides);
    // And on: what each says for the next windows, with nothing more read.
    let kept_refs: Vec<&Series> = series.iter().flatten().collect();
    let (mut kept_on, mut made_on) = (kept.clone(), made.clone());
    let mut differ = 0;
    for step in 1..=20 {
        let at = UtcMs(kept.at().0 + step * 2 * MINUTE);
        assert!(kept_on.update(&kept_refs, &zone, at) && made_on.update(&refs, &zone, at));
        for asked in 0..2 {
            let a = kept_on.forecast(&kept_refs, asked, &zone, at);
            let b = made_on.forecast(&refs, asked, &zone, at);
            differ += usize::from(format!("{a:?}") != format!("{b:?}"));
        }
    }
    assert_eq!(shown, 0, "outlooks that differ from one made at once");
    assert!(
        kept == made,
        "the kept history is another than one made of everything"
    );
    assert_eq!(differ, 0, "of 40 answers after");
    assert_eq!(world.built(), 1);
}

/// A reading stored hours late, in the window that is open, has all of it read and made anew:
/// what was kept walked past the moments that it changes.
#[test]
fn a_reading_stored_hours_late_has_all_of_it_made_anew() {
    let zone = Zone::utc();
    let world = World::new();
    let then = NOW - 20 * MINUTE;
    world.put("acme", history("acme", 30, OPEN, then));
    world.put("globex", history("globex", 20, OPEN, then));
    let both = kind(&["acme", "globex"]);
    let old = read_paged(&world, &both, &zone, UtcMs(then));
    let old = model_of(&old, &both, &zone, UtcMs(then));
    // Heard early in the open window, before a moment of the grid, and stored only now.
    let late = OPEN - LENGTH + 30 * MINUTE;
    world.add("acme", reading("acme", late, 30.0, OPEN));
    let job = job(&both, &zone);
    let Ok(taken) = take_in(&world.foresight.shared, &job, Some(old), late, UtcMs(NOW)) else {
        panic!("not read");
    };
    let fresh = read_paged(&world, &both, &zone, UtcMs(NOW));
    assert_eq!(world.built(), 1);
    assert!(taken.history == fresh.history, "what was kept was kept");
}

/// On a copy of a real store: `PACER_STORE_COPY=<folder> cargo test --release -p pacer --bin
/// pacer real_store_read_a_page_at_a_time -- --ignored --nocapture`. Each kind read a page at a
/// time, as the thread reads it, against one read of everything; and the time each takes.
/// Prints counts only.
#[test]
#[ignore = "needs a copy of a store"]
fn real_store_read_a_page_at_a_time() {
    use pacer_domain::LimitScope;
    let folder = std::path::PathBuf::from(std::env::var("PACER_STORE_COPY").unwrap());
    let store = Arc::new(pacer_store_sqlite::SqliteStore::open(&folder).unwrap());
    let ever = store
        .latest_limits(None, UtcMs(i64::MAX - 1))
        .unwrap()
        .value;
    let now = UtcMs(ever.iter().map(|it| it.at.0).max().unwrap() + MINUTE);
    let mut kinds: BTreeMap<String, BTreeMap<Option<AccountId>, BTreeSet<LimitId>>> =
        BTreeMap::new();
    for reading in &ever {
        if reading.scope == LimitScope::Pool {
            continue;
        }
        let name = format!("{}|{}", reading.provider, reading.identity());
        let limit = reading.limit();
        let of = kinds.entry(name).or_default();
        of.entry(limit.account.clone()).or_default().insert(limit);
    }
    let pages = Arc::clone(&store);
    let page = move |limit: &LimitId, time, most| Ok(pages.limit_page(limit, time, most)?.value);
    let foresight = Foresight::new(
        Box::new(page),
        Arc::new(ManualClock::at(now)),
        Box::new(|| {}),
        Box::new(|_| {}),
    );
    let zone = Zone::fixed(-300);
    let (mut same, mut kinds_seen) = (0, 0);
    for (nth, (name, accounts)) in kinds.into_iter().enumerate() {
        let accounts = accounts.into_iter().map(|(account, limits)| Holder {
            account,
            limits: limits.into_iter().collect(),
        });
        let kind = Kind {
            name,
            accounts: accounts.collect(),
        };
        let last = settled_at(now) - 1;
        let start = Instant::now();
        let (job, foreign) = (job(&kind, &zone), Arc::default());
        let paged = paged(&foresight.shared, &job, settled_at(now), &foreign).unwrap();
        let took_paged = start.elapsed();
        let start = Instant::now();
        let mut count = 0;
        let mut series: Vec<Option<Series>> = kind
            .accounts
            .iter()
            .map(|holder| {
                let all: Vec<LimitReading> = holder
                    .limits
                    .iter()
                    .flat_map(|it| store.limit_history(it, UtcMs(i64::MIN)).unwrap().value)
                    .collect();
                count += all.len();
                Series::of_keeping(all.iter(), UtcMs(last))
            })
            .collect();
        let refs: Vec<&Series> = series.iter().flatten().collect();
        let longest = refs.iter().max_by_key(|one| one.last_heard());
        let history = longest.map(|one| History::new(&refs, one.length_ms(), &zone, UtcMs(last)));
        drop(refs);
        if history.is_some() {
            for one in series.iter_mut().flatten() {
                one.forget(UtcMs(last));
            }
        }
        let took_once = start.elapsed();
        let equal =
            paged.history == history && format!("{:?}", paged.series) == format!("{series:?}");
        let refs: Vec<&Series> = series.iter().flatten().collect();
        let said = history.as_ref().map_or(0, |history| {
            let said = said_of(history, &refs, &zone, now);
            said.iter().filter(|it| it.starts_with("Some")).count()
        });
        let kept: usize = paged.series.iter().flatten().map(Series::bytes).sum();
        let history = paged.history.as_ref().map_or(0, History::bytes);
        eprintln!(
            "kind {nth}: {} holders, {count} readings, paged {took_paged:?}, once {took_once:?}, \
             same {equal}, forecasts said {said}; kept {} kB, of which the history {} kB",
            kind.accounts.len(),
            (kept + history) / 1000,
            history / 1000,
        );
        same += usize::from(equal);
        kinds_seen += 1;
    }
    assert_eq!(same, kinds_seen);
}

/// Nobody asked for ten days while readings came every minute. The job that the next ask
/// queues reads what came since a page at a time, takes what was kept on with it, and says
/// what one made of everything says.
#[test]
fn after_days_without_an_ask_what_came_is_read_a_page_at_a_time() {
    let world = World::new();
    world.put("acme", history("acme", 30, OPEN, NOW - 10 * MINUTE));
    let acme = kind(&["acme"]);
    world.ask(&acme, 1, NOW);
    world.worked_out(&acme, 1);
    world.reads();
    let later = NOW + 10 * DAY;
    let mut at = NOW;
    while at < later {
        let resets = OPEN + LENGTH * ((at - OPEN).div_euclid(LENGTH) + 1);
        #[allow(clippy::cast_precision_loss)]
        let level = ((at - (resets - LENGTH)) / MINUTE) as f64 / 4.0;
        world.add(
            "acme",
            reading("acme", at, level.min(100.0).round(), resets),
        );
        at += MINUTE;
    }
    world.foresight.heard(UtcMs(NOW));
    world.clock.set(UtcMs(later));
    world.ask(&acme, 2, later);
    world.until_done(&acme, 2);
    let reads = world.reads();
    let most = reads.iter().map(|it| it.gave).max().unwrap();
    assert!(most <= PAGE, "one read of {most} readings");
    assert!(
        reads.len() > 5 && reads.iter().all(|it| it.since >= NOW - LATE_MS),
        "{reads:?}"
    );
    assert_eq!(world.built(), 1);
    let (kept, made) = kept_and_made(&world, &acme, later);
    assert_eq!(kept, made);
    assert!(kept[0].starts_with("Some"), "{kept:?}");
}

/// The provider makes the window twice as long. Taken on job by job, what is kept is of the old
/// length, which says `notRead` of the new window; so it is made anew, of the new length, and
/// says what one made at once says.
#[test]
fn a_length_that_changes_while_it_is_taken_on_has_it_made_anew() {
    let world = World::new();
    world.put("acme", history("acme", 30, OPEN, NOW - 10 * MINUTE));
    let acme = kind(&["acme"]);
    world.ask(&acme, 1, NOW);
    world.worked_out(&acme, 1);
    let long = 2 * LENGTH;
    let resets = OPEN + long;
    let mut at = OPEN + MINUTE;
    let now = OPEN + long * 3 / 10;
    let mut level = 1.0;
    while at <= now {
        let mut one = reading("acme", at, level, resets);
        one.length_ms = Some(long);
        world.add("acme", one);
        level += 0.5;
        at += 20 * MINUTE;
    }
    world.foresight.heard(UtcMs(OPEN));
    world.clock.set(UtcMs(now));
    let ask = [Ask {
        holder: 0,
        percent: level - 0.5,
        resets: Some(UtcMs(resets)),
        length_ms: long,
    }];
    world.ask_of(&acme, &ask, 2, now);
    world.until_done(&acme, 2);
    let kept = world.ask_of(&acme, &ask, 2, now);
    assert_eq!(kept, once(&world, &acme, &ask, now));
    assert_eq!(kept, [Outlook::Unsaid(Unsaid::FirstWindow)]);
    assert_eq!(world.built(), 2);
}

/// A store, a keep and the forecasts the daemon has, with the forecaster at hand.
fn daemon_of_two() -> (Arc<MemoryStore>, Keep, Arc<Foresight>, Receiver<()>) {
    let store = MemoryStore::with_id(WriterId::new("w1"));
    let mut facts: Vec<Fact> = vec![];
    for (account, over) in [("acme", 8), ("globex", 6)] {
        facts.extend(
            history(account, over, OPEN, NOW)
                .into_iter()
                .map(Fact::Limit),
        );
    }
    let mut ledger = store.writer(WriterRole::Daemon).unwrap();
    let batch = Batch {
        facts,
        ..Batch::default()
    };
    ledger.apply(batch, &FlatRules::default()).unwrap();
    drop(ledger);
    let store = Arc::new(store);
    let (tell, told) = sync_channel(10);
    let pages = Arc::clone(&store);
    let page = move |limit: &LimitId, time, _| Ok(pages.limit_page(limit, time, 7)?.value);
    let foresight = Arc::new(
        Foresight::new(
            Box::new(page),
            Arc::new(ManualClock::at(UtcMs(NOW))),
            Box::new(move || _ = tell.try_send(())),
            Box::new(|_| {}),
        )
        .restless(),
    );
    let keep = Keep::default();
    keep.forecast_with(Box::new(Arc::clone(&foresight)));
    (store, keep, foresight, told)
}

fn ask_the_daemon(store: &MemoryStore, keep: &Keep) -> Value {
    let names = crate::open::window_names();
    let answers = Answers {
        store,
        names: &names,
        keep,
        zone: &Zone::utc(),
        now: UtcMs(NOW),
        lag: None,
        online: &LimitsOnline::default(),
        said_again: &[],
        version: "0",
        switcher: &Switcher::default,
        logins: None,
    };
    let reply = pacer_daemon::reply(&answers, "/v1/limits/forecast").unwrap();
    serde_json::from_str(&reply.body).unwrap()
}

fn wait_until(foresight: &Foresight, name: &str, is_done: impl Fn(&Model) -> bool) {
    let start = Instant::now();
    loop {
        {
            let kinds = lock(&foresight.shared.kinds);
            if let Some(kept) = kinds.get(name)
                && !kept.away
                && kept.model.as_deref().is_some_and(&is_done)
            {
                return;
            }
        }
        assert!(start.elapsed() < WAIT, "never done");
        thread::yield_now();
    }
}

fn history_of(foresight: &Foresight, name: &str) -> History {
    let kinds = lock(&foresight.shared.kinds);
    kinds[name]
        .model
        .as_deref()
        .unwrap()
        .history
        .clone()
        .unwrap()
}

/// The daemon stores a reading heard two hours ago (before `settled`), and an answer for the
/// forecasts comes between that write and the daemon's tell: what the forecaster keeps is what
/// one made at once of the same store, and the tell that follows leaves it so.
#[test]
fn an_ask_between_a_write_and_its_tell_still_finds_a_late_reading() {
    let name = "agent-a|hours";
    {
        let (store, keep, foresight, told) = daemon_of_two();
        let _ = ask_the_daemon(&store, &keep);
        told.recv_timeout(WAIT).unwrap();
        let first = store.revision().unwrap();
        wait_until(&foresight, name, |model| model.of == first);
        let late = OPEN - LENGTH + 30 * MINUTE;
        let from = store.revision().unwrap();
        let mut ledger = store.writer(WriterRole::Daemon).unwrap();
        let batch = Batch {
            facts: vec![Fact::Limit(reading("acme", late, 30.0, OPEN))],
            ..Batch::default()
        };
        let changes = ledger.apply(batch, &FlatRules::default()).unwrap();
        drop(ledger);
        // An answer before the tell.
        let _ = ask_the_daemon(&store, &keep);
        wait_until(&foresight, name, |model| model.of == changes.revision);
        let kept = history_of(&foresight, name);
        // What one made then of the same store has.
        let (fresh_store, fresh_keep, fresh, fresh_told) = daemon_of_two();
        let mut ledger = fresh_store.writer(WriterRole::Daemon).unwrap();
        let batch = Batch {
            facts: vec![Fact::Limit(reading("acme", late, 30.0, OPEN))],
            ..Batch::default()
        };
        ledger.apply(batch, &FlatRules::default()).unwrap();
        drop(ledger);
        let _ = ask_the_daemon(&fresh_store, &fresh_keep);
        fresh_told.recv_timeout(WAIT).unwrap();
        let fresh_revision = fresh_store.revision().unwrap();
        wait_until(&fresh, name, |model| model.of == fresh_revision);
        let made = history_of(&fresh, name);
        // The tell.
        let news = pacer_engine::News {
            from,
            to: changes.revision,
            topics: changes.topics.into_iter().collect(),
            read: Some(UtcMs(late)),
            ..pacer_engine::News::default()
        };
        let midnights = Midnights {
            today: UtcMs(NOW - 12 * HOUR),
            yesterday: UtcMs(NOW - 36 * HOUR),
        };
        keep.hear(&news, midnights);
        // The next ask after the tell has it made anew.
        let _ = ask_the_daemon(&store, &keep);
        let shared = &foresight.shared;
        wait_until(&foresight, name, |model| {
            model.of == changes.revision && shared.late_of(name) >= model.settled
        });
        assert!(
            history_of(&foresight, name) == made,
            "not made anew after the tell"
        );
        assert!(kept == made, "kept for a while what one made then is not");
    }
}

/// The property, with the clock set back by up to an hour now and then (asked at that
/// earlier time), and asks at a window's end, a millisecond before and after.
#[test]
#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
fn a_forecast_kept_is_one_made_at_once_with_the_clock_set_back_and_asks_at_window_ends() {
    let (mut compared, mut said, mut backs, mut edges) = (0, 0, 0, 0);
    let mut differ: Vec<String> = vec![];
    for seed in 11..=13 {
        let mut dice = Dice(seed);
        let world = World::new();
        world.put("acme", history("acme", 12, OPEN, NOW - 40 * MINUTE));
        world.put("globex", history("globex", 8, OPEN, NOW - 40 * MINUTE));
        let both = kind(&["acme", "globex"]);
        world.ask(&both, 1, NOW);
        world.worked_out(&both, 1);
        let until = OPEN + 4 * LENGTH;
        let mut coming: Vec<(i64, &str, LimitReading)> = vec![];
        for (account, half) in [("acme", 1.0), ("globex", 0.5)] {
            let (mut at, mut level, mut busy, mut window) = (NOW - 35 * MINUTE, 30.0, 0.5, -1);
            while at < until {
                at += MINUTE + (dice.next() * 11.0 * MINUTE as f64) as i64;
                let nth = (at - OPEN).div_euclid(LENGTH);
                if nth != window {
                    (level, busy, window) = (0.0, dice.next(), nth);
                }
                if dice.next() < busy {
                    level = (level + dice.next() * 3.0 * half).min(100.0);
                }
                let resets = OPEN + LENGTH * (nth + 1);
                let delay = if dice.next() < 0.03 {
                    2 * HOUR + (dice.next() * HOUR as f64) as i64
                } else {
                    (dice.next() * 50.0 * MINUTE as f64) as i64
                };
                let one = reading(account, at, level.round(), resets);
                coming.push((at + delay, account, one));
            }
        }
        coming.sort_by_key(|it| it.0);
        let (mut now, mut revision, mut stored) = (NOW, 1, 0);
        while now < until {
            now += MINUTE + (dice.next() * 24.0 * MINUTE as f64) as i64;
            // Now and then onto a window's end, or a millisecond either side.
            let end = OPEN + LENGTH * ((now - OPEN).div_euclid(LENGTH) + 1);
            if end - now < 25 * MINUTE && dice.next() < 0.5 {
                now = end + [-1, 0, 1][(dice.next() * 3.0) as usize % 3];
                edges += 1;
            }
            world.clock.set(UtcMs(now));
            let due = coming[stored..].partition_point(|it| it.0 <= now);
            if due > 0 {
                let batch = &coming[stored..stored + due];
                for (_, account, one) in batch {
                    world.add(account, one.clone());
                }
                let heard = batch.iter().map(|it| it.2.at.0).min().unwrap();
                world.foresight.heard(UtcMs(heard));
                (revision, stored) = (revision + 1, stored + due);
            }
            // (clock, asked at)
            let mut times = vec![(now, now)];
            if dice.next() < 0.25 {
                let back = 5 * MINUTE + (dice.next() * 54.0 * MINUTE as f64) as i64;
                times.push((now - back, now - back));
                backs += 1;
            }
            for (clock, at) in times {
                world.clock.set(UtcMs(clock));
                let asks = world.asks(&both, at);
                world.ask_of(&both, &asks, revision, at);
                let kept = world.current(&both, &asks, revision, at);
                let fresh = once(&world, &both, &asks, at);
                if kept != fresh {
                    differ.push(format!(
                        "seed {seed}, {} min in (clock {} min back): kept {kept:?}\n  fresh {fresh:?}",
                        (at - NOW) / MINUTE,
                        (now - clock) / MINUTE
                    ));
                }
                compared += 1;
                said += kept
                    .iter()
                    .filter(|it| matches!(it, Outlook::Said(_)))
                    .count();
            }
            world.clock.set(UtcMs(now));
        }
    }
    eprintln!("{compared} compared, {said} said, {backs} set back, {edges} at window ends");
    for one in differ.iter().take(5) {
        eprintln!("{one}");
    }
    assert!(differ.is_empty(), "{} of {compared} differ", differ.len());
}

/// The rules of a limit compared, from the same forecasts as `/v1/limits/forecast`: the one
/// that gives a point is shown, with its numbers, and none is where it gives none.
#[test]
fn the_rules_compared_are_of_the_same_forecasts() {
    let daemon = Daemon::new();
    assert_eq!(daemon.whys(), [json!("building"), json!("building")]);
    daemon.told.recv_timeout(WAIT).unwrap();
    let answer = daemon.ask("/v1/limits/forecast");
    for (row, windows) in answer["forecasts"].as_array().unwrap().iter().zip([6, 8]) {
        let account = row["account"].as_str().unwrap();
        let target = format!("/v1/limits/forecast/compare?account={account}&window=hours");
        let compared = daemon.ask(&target);
        assert_eq!(compared["ownWindows"], windows, "{compared}");
        assert_eq!(compared["otherWindows"], 14 - windows, "{compared}");
        let rules = compared["rules"].as_array().unwrap();
        // Every rule: each has something to say here, 0.9's fits too.
        assert_eq!(rules.len(), Rule::ALL.len(), "{compared}");
        let missed: Vec<f64> = rules
            .iter()
            .map(|it| it["typicalMissPercent"].as_f64().unwrap())
            .collect();
        assert!(missed.windows(2).all(|it| it[0] <= it[1]), "{compared}");
        let of = |name: &str| rules.iter().find(|it| it["rule"] == name).unwrap();
        assert_eq!(of("average-pace")["beatsPace"], false);
        let kept = of("chosen-by-record");
        let shown: Vec<&Value> = rules.iter().filter(|it| it["shown"] == true).collect();
        if row["atResetPercent"].is_number() {
            assert_eq!(shown, [kept], "{compared}");
            for field in ["atResetPercent", "lowPercent", "highPercent"] {
                assert_eq!(kept[field], row[field], "{field}: {compared}");
            }
            assert_eq!(compared["chosen"], row["rule"]);
            assert_eq!(kept["beatsPace"], true);
            assert!(compared.get("why").is_none());
        } else {
            assert!(shown.is_empty(), "{compared}");
            assert_eq!(compared["why"], "noBetterThanPace");
            assert_eq!(kept["beatsPace"], false);
        }
    }
}

/// What was spent, as the store has it, of the accounts the limits are of: by quarter hour and
/// model family, with no amount where any of it has no price, and never `<synthetic>`.
#[test]
fn what_was_spent_is_read_from_the_store_by_the_accounts_of_the_limits() {
    use pacer_domain::{
        AccountLink, Evidence, Extras, ModelId, RequestId, SessionId, SourceId, Tokens, UsageTotal,
    };
    use pacer_ports::testing::request;

    let link = |at: i64, account: AccountId, session: Option<SessionId>| AccountLink {
        provider: request(0, RequestId::new("r0", None), 0).provider,
        writer: WriterId::new("w1"),
        at: UtcMs(at),
        account: Some(account),
        session,
        login: None,
        evidence: Evidence::Response,
        plan: None,
        name: None,
        extras: Extras::default(),
    };

    let store = MemoryStore::with_id(WriterId::new("w1"));
    let (acme, globex) = (limit("acme").account, limit("globex").account);
    let (acme, globex) = (acme.unwrap(), globex.unwrap());
    let quarter = |nth: i64| NOW - DAY + nth * 15 * MINUTE;
    let stranger = AccountId::in_realm("maker", "stranger");
    let mut facts: Vec<Fact> = vec![];
    for (who, session) in [
        (&acme, "s-acme"),
        (&globex, "s-globex"),
        (&stranger, "s-other"),
    ] {
        let session = SessionId::new(session);
        facts.push(Fact::from(link(quarter(0), who.clone(), Some(session))));
    }
    let mut asked = |at: i64, session: &str, model: &str, nth: u32| {
        let id = RequestId::new(format!("r{nth}"), None);
        let mut made = request(at, id, 100);
        made.session = Some(SessionId::new(session));
        made.model = Some(ModelId::new(model));
        facts.push(Fact::from(made));
    };
    // A priced quarter hour of acme's, one with a request that has no price, one of nothing
    // but `<synthetic>`, and one with both a priced request and `<synthetic>`.
    asked(quarter(1) + MINUTE, "s-acme", "model-a", 1);
    asked(quarter(1) + 2 * MINUTE, "s-acme", "model-a", 2);
    asked(quarter(2) + MINUTE, "s-acme", "model-a", 3);
    asked(quarter(2) + 2 * MINUTE, "s-acme", FlatRules::UNPRICED, 4);
    asked(quarter(3) + MINUTE, "s-acme", "<synthetic>", 5);
    asked(quarter(4) + MINUTE, "s-acme", "model-a", 6);
    asked(quarter(4) + 2 * MINUTE, "s-acme", "<synthetic>", 7);
    asked(quarter(1) + MINUTE, "s-globex", "model-a", 8);
    // Of nobody the limits are of.
    asked(quarter(1) + MINUTE, "s-other", "model-a", 9);
    let mut ledger = store.writer(WriterRole::Daemon).unwrap();
    ledger
        .apply(
            Batch {
                facts,
                ..Batch::default()
            },
            &FlatRules::default(),
        )
        .unwrap();
    // A total of a quarter hour of globex's that says no number of requests: no price.
    let total = UsageTotal {
        provider: request(0, RequestId::new("r0", None), 0).provider,
        writer: WriterId::new("w1"),
        other_writers: vec![],
        source: SourceId::new("bill"),
        reader: 1,
        at: UtcMs(quarter(5) + MINUTE),
        session: None,
        turn: None,
        from: Some(UtcMs(quarter(5))),
        to: Some(UtcMs(quarter(6))),
        account: Some(globex.clone()),
        model: Some(ModelId::new("model-a")),
        requests: None,
        tokens: Tokens {
            input: Some(1_000),
            ..Tokens::default()
        },
        cost: None,
        counted: true,
        extras: Extras::default(),
    };
    let batch = Batch {
        facts: vec![Fact::from(total)],
        ..Batch::default()
    };
    ledger.apply(batch, &FlatRules::default()).unwrap();
    drop(ledger);

    let accounts = [Some(acme.clone()), None, Some(globex.clone())];
    let spent = spend(&store, &accounts).unwrap();
    let of = |who: &AccountId| {
        let spent = spent.of(who).iter();
        let nth = |it: &Spent| (it.slot.start().0 - quarter(0)) / (15 * MINUTE);
        spent.map(|it| (nth(it), it.dollars)).collect::<Vec<_>>()
    };
    // 110 tokens a request at 3 nano-dollars a token.
    let request = 110.0 * 3.0 / 1e9;
    let acme_spent = of(&acme);
    assert_eq!(acme_spent.len(), 3, "{acme_spent:?}");
    assert_eq!(acme_spent[0].0, 1);
    assert!((acme_spent[0].1.unwrap() - 2.0 * request).abs() < 1e-15);
    assert_eq!(acme_spent[1], (2, None));
    assert_eq!(acme_spent[2].0, 4);
    assert!((acme_spent[2].1.unwrap() - request).abs() < 1e-15);
    let globex_spent = of(&globex);
    assert_eq!(globex_spent.len(), 2, "{globex_spent:?}");
    assert!((globex_spent[0].1.unwrap() - request).abs() < 1e-15);
    assert_eq!(globex_spent[1], (5, None));
    assert!(spent.of(&stranger).is_empty());
    let none = spend(&store, &[None, None]).unwrap();
    assert_eq!(none, Spend::NONE);
}

/// All that was ever spent is read a page of days at a time, and is what one read of all of it
/// gives: every quarter hour of it once, also the first and the last and those where one page
/// ends and the next begins.
#[test]
fn what_was_spent_over_many_pages_of_days_is_all_there_once() {
    use pacer_domain::{AccountLink, Evidence, Extras, ModelId, RequestId, SessionId};
    use pacer_ports::testing::request;

    let store = MemoryStore::with_id(WriterId::new("w1"));
    let acme = limit("acme").account.unwrap();
    let first = (NOW - 200 * DAY).div_euclid(DAY) * DAY;
    let link = AccountLink {
        provider: request(0, RequestId::new("r0", None), 0).provider,
        writer: WriterId::new("w1"),
        at: UtcMs(first - DAY),
        account: Some(acme.clone()),
        session: Some(SessionId::new("s-acme")),
        login: None,
        evidence: Evidence::Response,
        plan: None,
        name: None,
        extras: Extras::default(),
    };
    let mut facts = vec![Fact::from(link)];
    // A request at each midnight and one a minute before it, for 200 days: whichever days a
    // page ends with, a quarter hour is on each side of where it does.
    let mut made = 0;
    for day in 0..200 {
        for at in [first + day * DAY, first + (day + 1) * DAY - MINUTE] {
            made += 1;
            let mut one = request(at, RequestId::new(format!("r{made}"), None), 100);
            one.session = Some(SessionId::new("s-acme"));
            one.model = Some(ModelId::new("model-a"));
            facts.push(Fact::from(one));
        }
    }
    let mut ledger = store.writer(WriterRole::Daemon).unwrap();
    let batch = Batch {
        facts,
        ..Batch::default()
    };
    ledger.apply(batch, &FlatRules::default()).unwrap();
    drop(ledger);

    let spent = spend(&store, &[Some(acme.clone())]).unwrap();
    let spent = spent.of(&acme);
    assert_eq!(spent.len(), 400);
    let request = 110.0 * 3.0 / 1e9;
    for (nth, one) in spent.iter().enumerate() {
        let day = i64::try_from(nth / 2).unwrap();
        let at = match nth % 2 {
            0 => first + day * DAY,
            _ => first + (day + 1) * DAY - 15 * MINUTE,
        };
        assert_eq!(one.slot.start().0, at, "{nth}");
        assert!((one.dollars.unwrap() - request).abs() < 1e-15, "{nth}");
    }
}
