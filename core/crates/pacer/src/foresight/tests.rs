#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

use std::sync::atomic::Ordering;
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

/// A forecaster that reads from `readings`, and waits before each read for as long as
/// somebody holds `gate` shut.
struct World {
    readings: Arc<Mutex<BTreeMap<LimitId, Vec<LimitReading>>>>,
    gate: Arc<Mutex<Option<Receiver<()>>>>,
    told: Receiver<()>,
    clock: Arc<ManualClock>,
    foresight: Foresight,
}

impl World {
    fn new() -> Self {
        let readings: Arc<Mutex<BTreeMap<LimitId, Vec<LimitReading>>>> = Arc::default();
        let gate: Arc<Mutex<Option<Receiver<()>>>> = Arc::default();
        let (tell, told) = sync_channel(100);
        let (them, shut) = (Arc::clone(&readings), Arc::clone(&gate));
        let read = move |limit: &LimitId| {
            if let Some(gate) = lock(&shut).as_ref() {
                gate.recv().unwrap();
            }
            Ok(lock(&them).get(limit).cloned().unwrap_or_default())
        };
        let clock = Arc::new(ManualClock::at(UtcMs(NOW)));
        let foresight = Foresight::new(
            Box::new(read),
            Arc::clone(&clock) as Arc<dyn Clock>,
            Box::new(move || _ = tell.try_send(())),
            Box::new(|said| panic!("{said}")),
        );
        Self {
            readings,
            gate,
            told,
            clock,
            foresight,
        }
    }

    fn put(&self, account: &str, readings: Vec<LimitReading>) {
        lock(&self.readings).insert(limit(account), readings);
    }

    fn ask(&self, kind: &Kind, revision: u64, now: i64) -> Vec<Outlook> {
        let asked: Vec<usize> = (0..kind.accounts.len()).collect();
        let zone = Zone::utc();
        self.foresight
            .at_reset(kind, &asked, Revision(revision), &zone, UtcMs(now))
    }

    /// What it says once it has worked it out.
    fn worked_out(&self, kind: &Kind, revision: u64) -> Vec<Outlook> {
        self.told.recv_timeout(WAIT).unwrap();
        self.ask(kind, revision, NOW)
    }

    fn built(&self) -> usize {
        self.foresight.shared.built.load(Ordering::Relaxed)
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

    // Kept, an ask takes only what happened since the last one.
    let start = Instant::now();
    for minute in 0..100 {
        let outlooks = world.ask(&both, 1, NOW + minute * 1000);
        assert!(matches!(outlooks[0], Outlook::Said(_)));
    }
    let each = start.elapsed() / 100;
    eprintln!("an ask of two accounts, kept: {each:?}");
    assert!(each < Duration::from_millis(50), "{each:?}");
    assert_eq!(world.built(), 1);
    assert!(world.foresight.bytes() > 0);
}

#[test]
fn what_is_read_since_is_taken_on_and_meanwhile_what_there_was_is_said() {
    let world = World::new();
    world.put("acme", history("acme", 8, OPEN, NOW - 40 * MINUTE));
    let acme = kind(&["acme"]);
    assert_eq!(world.ask(&acme, 1, NOW), [BUILDING]);
    let before = said(&world.worked_out(&acme, 1)[0]).clone();

    // A reading that is new: what there was is said until it is taken in.
    let mut readings = history("acme", 8, OPEN, NOW - 40 * MINUTE);
    readings.push(reading("acme", NOW - MINUTE, 70.0, OPEN));
    world.put("acme", readings);
    assert_eq!(world.ask(&acme, 2, NOW), [Outlook::Said(before.clone())]);
    let after = said(&world.worked_out(&acme, 2)[0]).clone();
    assert!(
        after.percent >= 70.0 && after.percent > before.percent,
        "{after:?}"
    );
    // Taken on, and not worked out anew.
    assert_eq!(world.built(), 1);
    assert!(world.told.try_recv().is_err());
    assert_eq!(world.ask(&acme, 2, NOW), [Outlook::Said(after)]);
    assert!(world.told.recv_timeout(Duration::from_millis(100)).is_err());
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
    let outlooks = world.worked_out(&acme_again, 3);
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
    world.ask(&others, 1, NOW);
    let outlooks = world.worked_out(&others, 1);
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
fn a_rule_is_said_in_a_word() {
    assert_eq!(word("past + recent pace"), "past-recent-pace");
    assert_eq!(word("average pace"), "average-pace");
    assert_eq!(word("stays"), "stays");
}

/// What the daemon answers with the forecasts that `pacer daemon` has, from a store.
#[test]
fn the_route_answers_from_the_forecasts_of_a_store() {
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
    let from = Arc::clone(&store);
    let read = move |limit: &LimitId| Ok(from.limit_history(limit, UtcMs(0))?.value);
    keep.forecast_with(Box::new(Foresight::new(
        Box::new(read),
        Arc::new(ManualClock::at(UtcMs(NOW))),
        Box::new(move || _ = tell.try_send(())),
        Box::new(|said| panic!("{said}")),
    )));
    let names = crate::open::window_names();
    let ask = |target: &str| -> Value {
        let answers = Answers {
            store: store.as_ref(),
            names: &names,
            keep: &keep,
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
    };
    let first = ask("/v1/limits/forecast");
    let whys = first["forecasts"].as_array().unwrap().iter();
    let whys: Vec<_> = whys.map(|it| it["why"].clone()).collect();
    assert_eq!(whys, [json!("building"), json!("building")], "{first}");
    told.recv_timeout(WAIT).unwrap();
    let answer = ask("/v1/limits/forecast");
    eprintln!("{answer}");
    let forecasts = answer["forecasts"].as_array().unwrap();
    assert_eq!(forecasts.len(), 2);
    // In the order of `/v1/accounts`.
    for (forecast, account) in forecasts.iter().zip(["globex", "acme"]) {
        assert_eq!(forecast["account"], account, "{answer}");
        assert_eq!(forecast["window"], "hours");
        assert_eq!(forecast["resetsAt"], "2026-03-07T14:30:00Z");
        assert!(
            forecast["atResetPercent"].as_f64().unwrap() >= 40.0,
            "{answer}"
        );
        assert!(forecast["rule"].is_string() && forecast.get("why").is_none());
    }
    let globex = ask("/v1/limits/forecast?account=glob");
    assert_eq!(globex["forecasts"].as_array().unwrap().len(), 1);
    assert_eq!(globex["forecasts"][0], forecasts[0]);
}
