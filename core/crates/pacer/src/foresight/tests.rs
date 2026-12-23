#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, sync_channel};
use std::time::Instant;

use pacer_daemon::answers::Answers;
use pacer_daemon::{Keep, LimitsOnline};
use pacer_domain::{AccountId, Fact, Switcher, WriterId};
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
const WAIT: Duration = Duration::from_secs(20);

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
        let read = move |limit: &LimitId, since: UtcMs| {
            if let Some(gate) = lock(&shut).as_ref() {
                gate.recv().unwrap();
            }
            assert!(!lock(&wrong).contains(limit), "as the test has it");
            if no_room.load(Atomic::Relaxed) {
                return Err(pacer_ports::StoreError::Full);
            }
            let all = lock(&them).get(limit).cloned().unwrap_or_default();
            let new: Vec<LimitReading> = all.into_iter().filter(|it| it.at >= since).collect();
            lock(&counted).push(Read1 {
                limit: limit.clone(),
                since: since.0,
                gave: new.len(),
            });
            Ok(new)
        };
        let clock = Arc::new(ManualClock::at(UtcMs(NOW)));
        let says = Arc::clone(&said);
        let foresight = Foresight::new(
            Box::new(read),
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

    // Of one that came hours after it was heard, all of it is read again.
    world.add("globex", reading("globex", NOW - 3 * HOUR, 30.0, OPEN));
    world.foresight.heard(UtcMs(NOW - 3 * HOUR));
    world.ask(&both, 3, NOW);
    world.until_done(&both, 3);
    let reads = world.reads();
    assert!(reads.iter().all(|it| it.since == i64::MIN), "{reads:?}");
}

#[test]
fn what_is_kept_of_readings_makes_the_same_series() {
    let mut readings = history("acme", 40, OPEN, NOW);
    // Of every kind of reading a series reads: one of no time, one of no reset, one of no
    // length, one long ago, and two at the same moment.
    let mut undated = reading("acme", NOW - HOUR, 55.0, OPEN);
    undated.undated = true;
    let mut no_reset = reading("acme", NOW - 2 * HOUR, 20.0, OPEN);
    no_reset.resets = None;
    let mut no_length = reading("acme", NOW - 90 * MINUTE, 30.0, OPEN);
    no_length.length_ms = None;
    let long_ago = reading("acme", -5 * DAY, 3.0, -5 * DAY + HOUR);
    let twice = reading("acme", NOW - 3 * HOUR, 25.0, OPEN);
    readings.extend([undated, no_reset, no_length, long_ago, twice.clone(), twice]);
    let mut points: Vec<Point> = readings.iter().filter_map(Point::of).collect();
    points.sort_by(Point::order);
    let heard = Heard::of(points.iter().copied());
    assert!(heard.points().eq(points.iter().copied()));
    assert_eq!(heard.series(), Series::of(&readings));
    // A few bytes each.
    eprintln!("{} readings in {} bytes", points.len(), heard.bytes());
    assert!(heard.gaps.len() < points.len() * 6);

    // Taken on with what was read again since.
    let since = NOW - 100 * MINUTE;
    let new: Vec<Point> = points.iter().copied().filter(|it| it.at >= since).collect();
    assert!(heard.and(since, &new).is_none());
    let mut more = new.clone();
    more.push(Point {
        at: NOW,
        said: Said {
            fraction: 0.81,
            ..more[0].said
        },
    });
    let taken_on = heard.and(since, &more).unwrap();
    assert_eq!(taken_on.points().count(), points.len() + 1);
    let fewer = &new[1..];
    assert_eq!(heard.and(since, fewer).unwrap().count, points.len() - 1);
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
    // Without reading it all again.
    let reads = world.reads();
    assert!(reads.last().is_some_and(|it| it.since == NOW - LATE_MS));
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
    world.until(&both, |model| model.walked == UtcMs(later));
    // A window open then is building until the thread walked to it.
    let then = OPEN + 14 * DAY;
    world.clock.set(UtcMs(then));
    let mut asks = world.asks(&both, NOW);
    for ask in &mut asks {
        ask.resets = Some(UtcMs(then + HOUR));
    }
    assert_eq!(world.ask_of(&both, &asks, 1, then), [BUILDING, BUILDING]);
    world.told.recv_timeout(WAIT).unwrap();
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
        let (from, wrong) = (Arc::clone(&store), Arc::clone(&broken));
        let read = move |limit: &LimitId, since| {
            assert!(!wrong.load(Atomic::Relaxed), "as the test has it");
            Ok(from.limit_history(limit, since)?.value)
        };
        keep.forecast_with(Box::new(Foresight::new(
            Box::new(read),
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
    eprintln!("{answer}");
    let forecasts = answer["forecasts"].as_array().unwrap();
    assert_eq!(forecasts.len(), 2);
    // In the order of `/v1/accounts`.
    for (forecast, account) in forecasts.iter().zip(["globex", "acme"]) {
        assert_eq!(forecast["account"], account, "{answer}");
        assert_eq!(forecast["window"], "hours");
        assert_eq!(forecast["resetsAt"], "2026-03-07T14:30:00Z");
        let at_reset = forecast["atResetPercent"].as_f64().unwrap();
        assert!(at_reset >= 40.0, "{answer}");
        assert!(
            at_reset >= forecast["usedPercent"].as_f64().unwrap(),
            "{answer}"
        );
        assert!(forecast["rule"].is_string() && forecast.get("why").is_none());
    }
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
