//! The live estimates, kept for the daemon: worked out on their own thread, told of once there
//! are some, and of a new whole point at once but of a new tenth at most every 15 s.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

use std::sync::Condvar;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use pacer_domain::RequestId;
use pacer_ports::testing::{FlatRules, ManualClock, request};
use pacer_ports::{CountedRequest, Holder, Readings};
use serde_json::json;

use super::*;

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const WEEK: i64 = 7 * 24 * HOUR;
/// 2026-03-07 12:00 UTC.
const NOW: i64 = 1_772_884_800_000;
/// Far from now.
const RESETS: i64 = NOW + 3 * 24 * HOUR;
/// A point of the limit costs so many dollars.
const DOLLARS_A_POINT: f64 = 4.0;
/// How long a test waits for the thread before it fails: it only bounds a hang.
const WAIT: Duration = Duration::from_secs(120);

fn account() -> AccountId {
    AccountId::new("maker/acme")
}

fn reading(at: i64, percent: f64) -> LimitReading {
    resetting(at, percent, RESETS)
}

fn resetting(at: i64, percent: f64, resets: i64) -> LimitReading {
    let reading = json!({ "provider": "agent-a", "writer": "w1", "at": at, "source": "plugin",
        "account": "maker/acme", "window": "week", "window_kind": "fixed", "length_ms": WEEK,
        "scope": "account", "fraction": percent / 100.0, "resets": resets });
    serde_json::from_value(reading).unwrap()
}

/// Of a source that reads in whole points and up to a point under the truth.
fn low(at: i64, percent: f64) -> LimitReading {
    let reading = json!({ "provider": "agent-a", "writer": "w1", "at": at, "source": "statusline",
        "account": "maker/acme", "window": "week", "window_kind": "fixed", "length_ms": WEEK,
        "scope": "account", "fraction": percent / 100.0, "resets": RESETS, "step": 0.01,
        "low_by": 0.01 });
    serde_json::from_value(reading).unwrap()
}

fn kind() -> Kind {
    Kind {
        name: "agent-a|week".to_owned(),
        accounts: vec![Holder {
            account: Some(account()),
            limits: vec![reading(0, 0.0).limit()],
        }],
    }
}

struct World {
    readings: Arc<Mutex<Vec<LimitReading>>>,
    requests: Arc<Mutex<Vec<CountedRequest>>>,
    clock: Arc<ManualClock>,
    told: Arc<AtomicUsize>,
    /// How often the thread began to read all of it, and how many parts of time it read the
    /// requests of.
    alls: Arc<AtomicUsize>,
    parts: Arc<AtomicUsize>,
    /// While false, whoever reads requests waits.
    open: Arc<(Mutex<bool>, Condvar)>,
    live: Live,
    /// What the limit truly is, and the last reading of it.
    level: f64,
    read: (i64, f64),
    resets: i64,
}

impl World {
    /// A limit that rose a quarter point a dollar for 30 hours to 5 minutes ago, spent each
    /// minute, more in some hours than in others, read every 5 minutes in whole points.
    fn new() -> Self {
        Self::resetting(RESETS)
    }

    /// The same, of a window that resets at `resets`.
    fn resetting(resets: i64) -> Self {
        Self::made(resets, Live::restless)
    }

    /// The same, with the thread as `rests` has it.
    fn made(resets: i64, rests: impl FnOnce(Live) -> Live) -> Self {
        let clock = Arc::new(ManualClock::at(UtcMs(NOW)));
        let readings: Arc<Mutex<Vec<LimitReading>>> = Arc::default();
        let requests: Arc<Mutex<Vec<CountedRequest>>> = Arc::default();
        let told = Arc::new(AtomicUsize::new(0));
        let pages = Arc::clone(&readings);
        let page = move |limit: &LimitId, time: Range<UtcMs>, _most| {
            let readings: Vec<LimitReading> = lock(&pages)
                .iter()
                .filter(|it: &&LimitReading| it.limit() == *limit && time.contains(&it.at))
                .cloned()
                .collect();
            Ok(Readings {
                readings,
                more_from: None,
            })
        };
        let made = Arc::clone(&requests);
        let (alls, parts) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let open = Arc::new((Mutex::new(true), Condvar::new()));
        let (began, read, held) = (Arc::clone(&alls), Arc::clone(&parts), Arc::clone(&open));
        let counted = move |time: Range<UtcMs>, _most| {
            if time.start.0 < NOW - HORIZON_MS {
                began.fetch_add(1, Ordering::SeqCst);
            }
            read.fetch_add(1, Ordering::SeqCst);
            let mut is_open = lock(&held.0);
            while !*is_open {
                is_open = held.1.wait(is_open).unwrap();
            }
            drop(is_open);
            let mut requests: Vec<CountedRequest> = lock(&made)
                .iter()
                .filter(|it: &&CountedRequest| time.contains(&it.request.at))
                .cloned()
                .collect();
            requests.sort_by_key(|it| it.request.at);
            Ok(CountedPage {
                requests,
                more_from: None,
            })
        };
        let telling = Arc::clone(&told);
        let live = Live::new(
            Box::new(page),
            Box::new(counted),
            Arc::new(FlatRules::default()),
            Arc::clone(&clock) as Arc<dyn Clock>,
            Arc::new(move || {
                telling.fetch_add(1, Ordering::SeqCst);
            }),
            Box::new(|_| {}),
        );
        let mut world = Self {
            readings,
            requests,
            clock,
            told,
            alls,
            parts,
            open,
            live: rests(live),
            level: 10.0,
            read: (0, 0.0),
            resets,
        };
        let from = NOW - 30 * HOUR - 5 * MINUTE;
        for minute in 0..30 * 60 {
            let at = from + minute * MINUTE;
            world.spend(
                at,
                [0.05, 0.1, 0.15][usize::try_from(at / HOUR % 3).unwrap()],
            );
            if minute % 5 == 4 {
                world.reads(at + 1);
            }
        }
        world
    }

    fn spend(&mut self, at: i64, dollars: f64) {
        // Three nanodollars a token.
        let tokens = (dollars * 1e9 / 3.0).round() as u64;
        let id = RequestId::known_as(format!("r{at}-{}", lock(&self.requests).len()));
        lock(&self.requests).push(CountedRequest {
            account: Some(account()),
            request: request(at, id, tokens),
        });
        self.level += dollars / DOLLARS_A_POINT;
    }

    fn reads(&mut self, at: i64) {
        let percent = self.level.floor();
        lock(&self.readings).push(resetting(at, percent, self.resets));
        self.read = (at, percent);
    }

    fn ask(&self) -> Option<LiveNow> {
        self.ask_of(&kind(), &[])
    }

    /// Asks about the limit as one of `kind`, that counts `models`.
    fn ask_of(&self, kind: &Kind, models: &[&str]) -> Option<LiveNow> {
        let ask = LiveAsk {
            holder: 0,
            percent: self.read.1,
            read_at: UtcMs(self.read.0),
            resets: Some(UtcMs(self.resets)),
            length_ms: WEEK,
            models: models.iter().map(|it| (*it).to_owned()).collect(),
            plan: None,
        };
        let now = self.clock.now();
        self.live.live(kind, &[ask], now).pop().flatten()
    }

    /// Whoever reads requests waits from now on, or goes on.
    fn open(&self, is_open: bool) {
        *lock(&self.open.0) = is_open;
        self.open.1.notify_all();
    }

    fn alls(&self) -> usize {
        self.alls.load(Ordering::SeqCst)
    }

    fn told(&self) -> usize {
        self.told.load(Ordering::SeqCst)
    }
}

/// What `answer` gives once it gives something, waiting for the thread.
fn until<T>(mut answer: impl FnMut() -> Option<T>) -> T {
    let began = Instant::now();
    loop {
        if let Some(it) = answer() {
            return it;
        }
        assert!(began.elapsed() < WAIT, "the thread did not answer");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn there_is_an_estimate_once_it_is_worked_out_and_whoever_asked_is_told() {
    let mut world = World::new();
    world.spend(NOW - 2 * MINUTE, 6.0);
    assert_eq!(world.ask(), None, "nothing waits for the work");
    until(|| (world.told() > 0).then_some(()));
    let live = world.ask().unwrap();
    assert!(live.is_estimate);
    assert_eq!(live.basis, "own");
    // A point and a half was spent since the reading, at what each point took before.
    assert!(live.percent > world.read.1 + 1.0, "{live:?}");
    assert!(live.percent <= world.level + 0.5, "{live:?}");
    assert_eq!(live.whole, live.percent.floor());
    assert_eq!(live.added, live.whole - world.read.1);
    assert_eq!(live.until, UtcMs(world.read.0 + HOUR));
}

#[test]
fn a_new_whole_point_is_told_at_once_and_a_new_tenth_at_most_every_15_s() {
    let mut world = World::new();
    world.ask();
    until(|| world.ask());
    let (before, told) = (world.ask().unwrap(), world.told());

    // Two points, a moment after it was told: at once.
    world.clock.set(UtcMs(NOW + 1000));
    world.spend(NOW + 500, 2.0 * DOLLARS_A_POINT);
    world.live.late(UtcMs(NOW + 500));
    until(|| (world.told() > told).then_some(()));
    let mut points = world.ask().unwrap();
    assert!(points.whole > before.whole, "{points:?}");
    // Far enough from the next whole point for a tenth.
    if points.percent - points.whole > 0.6 {
        let told = world.told();
        world.spend(NOW + 600, DOLLARS_A_POINT / 2.0);
        world.live.late(UtcMs(NOW + 600));
        until(|| (world.told() > told).then_some(()));
        points = world.ask().unwrap();
    }

    // A tenth of a point, a moment later: not yet.
    let told = world.told();
    world.clock.set(UtcMs(NOW + 2000));
    world.spend(NOW + 1500, DOLLARS_A_POINT / 10.0);
    world.live.late(UtcMs(NOW + 1500));
    let tenth = until(|| world.ask().filter(|it| it.percent != points.percent));
    assert_eq!(tenth.whole, points.whole);
    thread::sleep(Duration::from_millis(50));
    assert_eq!(world.told(), told, "a tenth so soon is not told");

    // 15 s after it was told last.
    world.clock.set(UtcMs(NOW + 20_000));
    world.live.late(UtcMs(NOW + 1500));
    until(|| (world.told() > told).then_some(()));
}

#[test]
fn a_level_the_meters_have_not_read_has_no_estimate_until_they_have() {
    let mut world = World::new();
    world.ask();
    until(|| world.ask());
    world.clock.set(UtcMs(NOW + MINUTE));
    world.spend(NOW, 3.0 * DOLLARS_A_POINT);
    world.reads(NOW + 30_000);
    assert_eq!(world.ask(), None, "of the reading before");
    world.live.late(UtcMs(NOW));
    let live = until(|| world.ask());
    assert!(!live.is_estimate, "nothing was spent since: {live:?}");
    assert_eq!(live.percent, world.read.1);
    assert_eq!(live.added, 0.0);
}

#[test]
fn it_stops_an_hour_after_its_reading_unless_the_level_was_said_again() {
    let world = World::new();
    world.ask();
    until(|| world.ask());
    world.clock.set(UtcMs(world.read.0 + HOUR + 1));
    assert_eq!(world.ask(), None, "an hour old");

    // The same level heard again half an hour on, which no store keeps.
    let mut world = World::new();
    world.ask();
    until(|| world.ask());
    let again = world.read.0 + 30 * MINUTE;
    world.clock.set(UtcMs(again));
    world.live.said_again(&[reading(again, world.read.1)]);
    world.read.0 = again;
    let live = until(|| world.ask().filter(|it| it.until.0 > again));
    assert_eq!(live.until, UtcMs(again + HOUR));
    world.clock.set(UtcMs(again + 45 * MINUTE));
    assert!(world.ask().is_some());
}

/// Read at a level, an estimate over it, and the reset 20 minutes later: the estimate ends there,
/// and whoever waits for it to stop is told of it then, not an hour after the reading.
#[test]
fn an_estimate_of_the_window_that_was_read_ends_at_its_reset() {
    let resets = NOW + 15 * MINUTE;
    let mut world = World::resetting(resets);
    world.spend(NOW - 2 * MINUTE, 6.0);
    world.ask();
    let live = until(|| world.ask());
    assert!(live.is_estimate, "{live:?}");
    assert!(world.read.0 + HOUR > resets);
    assert_eq!(live.until, UtcMs(resets));
    assert_eq!(tell(&world.live.shared), Some(resets + 1));
}

/// What a source that reads low says first of what is taken on is believed after what the
/// meters believed last, as all of it in one go would be: no fall, and so no rise after it.
#[test]
fn a_low_reading_first_in_what_is_taken_on_does_not_drop_the_level() {
    let world = World::new();
    let level = world.read.1;
    let at = NOW + 3 * HOUR;
    world.clock.set(UtcMs(at));
    lock(&world.readings).push(low(at - 10 * MINUTE, level - 1.0));
    world.ask();
    let fresh = until(|| lock(&world.live.shared.state).fresh.clone());
    let key = (kind().name, Some(account()));
    let last = fresh.meters.last_read(&key).unwrap();
    assert_eq!((last.0, last.1), (UtcMs(at - 10 * MINUTE), level));
}

/// An estimate is of when what was spent was taken in, which the gate pads from (L5), not of
/// when it was asked.
#[test]
fn an_estimate_is_of_when_what_was_spent_was_taken_in() {
    let mut world = World::new();
    world.ask();
    let live = until(|| world.ask());
    assert_eq!(live.fed, UtcMs(NOW));
    world.clock.set(UtcMs(NOW + 30_000));
    assert_eq!(world.ask().unwrap().fed, UtcMs(NOW));
    world.spend(NOW + 20_000, 1.0);
    world.live.late(UtcMs(NOW + 20_000));
    let live = until(|| world.ask().filter(|it| it.fed.0 > NOW));
    assert_eq!(live.fed, UtcMs(NOW + 30_000));
}

/// The first answer asks about one kind of limit after the other, and the thread has begun to
/// read all of it for the first when the second is asked about. It does not read all of it for
/// the first alone and then again for both, which was seconds of a core twice: it begins again
/// with both, and the part it read is all that was for nothing.
#[test]
fn asked_about_more_while_all_is_read_it_is_not_all_read_twice() {
    let world = World::new();
    world.open(false);
    assert_eq!(world.ask(), None);
    until(|| (world.parts.load(Ordering::SeqCst) > 0).then_some(()));
    let mut other = kind();
    other.name = "agent-a|week of some".to_owned();
    assert_eq!(world.ask_of(&other, &["model-a"]), None);
    world.open(true);
    until(|| world.ask());
    until(|| world.ask_of(&other, &["model-a"]));
    assert_eq!(world.alls(), 2);
    // A whole read is of 71 days and of the hour since; the one given up of one day.
    let parts = world.parts.load(Ordering::SeqCst);
    assert!(
        (72..=75).contains(&parts),
        "{parts} parts of time were read"
    );
}

/// After all of it was read, it is not read again for some times as long as that took: what
/// is stored late, or asked otherwise, goes on from what there is until then. Each of them had
/// all of it read at once, which under use came to a core for most of the time.
#[test]
fn all_of_it_is_not_read_again_while_the_rest_after_it_lasts() {
    let mut world = World::made(RESETS, Live::rested_for_good);
    world.ask();
    let before = until(|| world.ask());
    assert_eq!(world.alls(), 1);

    // Something stored of long ago.
    world.live.late(UtcMs(i64::MIN));
    world.clock.set(UtcMs(NOW + 30_000));
    world.spend(NOW + 20_000, 6.0);
    let live = until(|| world.ask().filter(|it| it.fed.0 > NOW));
    assert!(live.percent > before.percent, "{live:?} after {before:?}");
    assert_eq!(world.alls(), 1);

    // The same limit asked about with something else: a different `LiveAsk`.
    assert!(world.ask_of(&kind(), &["opus"]).is_some());
    world.clock.set(UtcMs(NOW + 60_000));
    world.spend(NOW + 50_000, 6.0);
    world.live.late(UtcMs(NOW + 50_000));
    let after = until(|| world.ask().filter(|it| it.fed.0 > NOW + 30_000));
    assert!(after.percent > live.percent, "{after:?} after {live:?}");
    assert_eq!(world.alls(), 1);
}

/// And once the rest is over, it is read again without anything more being stored or asked.
#[test]
fn what_came_late_is_read_once_the_rest_is_over() {
    let world = World::new();
    world.ask();
    until(|| world.ask());
    assert_eq!(world.alls(), 1);
    world.live.late(UtcMs(i64::MIN));
    until(|| (world.alls() == 2).then_some(()));
    until(|| world.ask());
}
