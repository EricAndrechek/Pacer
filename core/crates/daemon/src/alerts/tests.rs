//! One look after the other, under a clock that stands still, with a store and somebody who
//! only writes down what they are told.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use pacer_api::{About, WindowName, WindowNames};
use pacer_domain::settings::SettingName;
use pacer_domain::{AccountId, Fact, ModelId, ProviderId, Request, Switcher, WriterId, Zone};
use pacer_engine::{Engine, News};
use pacer_ports::testing::{FlatRules, ManualClock, MemoryStore, RecordingNotifier};
use pacer_ports::{Batch, Clock, Folders, Notice, PlatformError, Store, Topic, Views};
use serde_json::{Value, json};

use super::*;
use crate::hub::Parts;
use crate::testing;
use crate::token::TokenFile;

/// 2026-03-07 12:00 UTC.
const NOW: i64 = 1_772_884_800_000;
const MINUTE: i64 = 60_000;
const WEEK: i64 = 7 * 24 * HOUR_MS;

/// A dollar for each token.
const DEAR: FlatRules = FlatRules {
    nano_per_token: 1_000_000_000,
    nano_per_token_b: 1_000_000_000,
    by_remote: true,
};

struct NoFolders;

impl Folders for NoFolders {
    fn look(
        &self,
        _: &ProviderId,
        _: &WriterId,
        _: UtcMs,
        _: &str,
    ) -> Option<pacer_domain::FolderObservation> {
        None
    }
}

struct World {
    store: Arc<MemoryStore>,
    clock: Arc<ManualClock>,
    hub: Arc<Hub>,
    notifier: Arc<RecordingNotifier>,
    opened: Arc<AtomicU32>,
    said: Arc<Mutex<Vec<String>>>,
}

impl World {
    /// Where somebody turned alerts on, and all that is there was read.
    fn new() -> Self {
        let world = Self::silent();
        world.hub.has_read_all();
        world.set(SettingName::AlertsOn, json!(true));
        world
    }

    fn silent() -> Self {
        let store = Arc::new(MemoryStore::with_id(WriterId::new("w1")));
        let clock = Arc::new(ManualClock::at(UtcMs(NOW)));
        let names = WindowNames::new([WindowName {
            window: "week",
            field: "week",
            label: "7-day",
            group: "weekly",
        }]);
        let said: Arc<Mutex<Vec<String>>> = Arc::default();
        let log = Arc::clone(&said);
        let hub = Hub::new(Parts {
            store: store.clone(),
            clock: clock.clone(),
            zone: Box::new(|_| Zone::fixed(0)),
            names,
            about: About::new("0", "w1".to_owned(), &[]),
            token: TokenFile::of("/nowhere".as_ref()),
            switcher: Box::new(Switcher::default),
            say: Box::new(move |sentence| log.lock().unwrap().push(sentence.to_owned())),
        });
        Self {
            store,
            clock,
            hub,
            notifier: Arc::default(),
            opened: Arc::default(),
            said,
        }
    }

    /// As when the daemon begins.
    fn begin(&self) -> Telling {
        let opened = Arc::clone(&self.opened);
        let with = Alerting {
            notifier: self.notifier.clone(),
            open: Box::new(move || {
                opened.fetch_add(1, Ordering::Relaxed);
            }),
            every: Duration::ZERO,
        };
        Telling::new(with, &self.hub)
    }

    fn store(&self, facts: impl IntoIterator<Item = Fact>) {
        let from = self.store.revision().unwrap();
        let batch = Batch {
            facts: facts.into_iter().collect(),
            ..Batch::default()
        };
        let mut ledger = self.store.writer(WriterRole::Daemon).unwrap();
        ledger.apply(batch, &DEAR).unwrap();
        drop(ledger);
        self.hub.announce(&News {
            from,
            to: self.store.revision().unwrap(),
            topics: [Topic::Limits, Topic::Usage, Topic::Accounts].into(),
            ..News::default()
        });
    }

    /// Does what only the thread that writes can do, while `then` runs.
    fn writing<T>(&self, then: impl FnOnce() -> T) -> T {
        let is_done = AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| {
                let (store, clock) = (self.store.as_ref(), self.clock.as_ref());
                let engine = Engine::new(store, &DEAR, clock, &NoFolders);
                loop {
                    let is_last = is_done.load(Ordering::Acquire);
                    for wanted in self.hub.bell.take_wanted() {
                        wanted(&engine, &self.hub);
                    }
                    if is_last {
                        return;
                    }
                    self.hub.bell.wait(Duration::from_millis(1));
                }
            });
            let answer = then();
            is_done.store(true, Ordering::Release);
            answer
        })
    }

    fn set(&self, name: SettingName, value: Value) {
        let value = Some(value).filter(|value| !value.is_null());
        self.writing(|| self.hub.change(name, value)).ok().unwrap();
    }

    fn holds(&self, name: &SettingName) -> Option<Value> {
        pacer_engine::holds(self.store.as_ref(), name).unwrap()
    }

    /// Looks once, and returns what was posted.
    fn look(&self, telling: &mut Telling) -> Vec<Notice> {
        self.writing(|| telling.look());
        self.notifier.take_posted()
    }

    /// The same, after what was read of the week a moment ago, and some time after the last
    /// time: a lower level is not believed at once.
    fn reads(&self, telling: &mut Telling, percent: u32) -> Vec<String> {
        self.wait(11 * MINUTE);
        self.store([self.week("acme", percent)]);
        let posted = self.look(telling);
        posted.into_iter().map(|it| it.body).collect()
    }

    fn wait(&self, ms: i64) {
        self.clock.sleep(Duration::from_millis(ms as u64));
    }

    fn week(&self, account: &str, percent: u32) -> Fact {
        let now = self.clock.now().0;
        let cycles = (now - NOW).div_euclid(WEEK);
        limit(
            json!({ "at": now, "account": format!("maker/{account}"), "window": "week",
            "scope": "account", "fraction": f64::from(percent) / 100.0,
            "resets": NOW + cycles * WEEK + 50 * HOUR_MS }),
        )
    }

    fn log(&self) -> Vec<String> {
        std::mem::take(&mut *self.said.lock().unwrap())
    }
}

fn limit(said: Value) -> Fact {
    let mut reading = json!({ "provider": "agent-a", "writer": "w1", "source": "plugin",
        "window_kind": "fixed", "length_ms": WEEK });
    let fields = said.as_object().unwrap().clone();
    reading.as_object_mut().unwrap().extend(fields);
    Fact::Limit(serde_json::from_value(reading).unwrap())
}

fn request(world: &World, id: &str, dollars: u64) -> Fact {
    let mut request: Request =
        testing::request(world.store.id(), id, world.clock.now().0, Some("/w/app"));
    request.tokens.output = Some(dollars);
    request.model = Some(ModelId::new("model-a"));
    request.into()
}

fn alert(limit: &str) -> SettingName {
    SettingName::AlertLimit {
        agent: ProviderId::new("agent-a"),
        limit: limit.to_owned(),
    }
}

fn muted() -> SettingName {
    SettingName::AlertsMutedUntil {
        agent: ProviderId::new("agent-a"),
        account: Some(AccountId::new("maker/acme")),
        limit: "week".to_owned(),
    }
}

#[test]
fn a_limit_that_fills_is_told_of_once_also_after_a_restart() {
    let world = World::new();
    world.set(alert("week"), json!({ "on": true, "at": [75, 90] }));
    let mut telling = world.begin();
    assert!(world.reads(&mut telling, 80).is_empty(), "it was so before");
    assert!(world.reads(&mut telling, 85).is_empty());
    let told = ["7-day usage hit 91% (threshold 90%)."];
    assert_eq!(world.reads(&mut telling, 91), told);
    assert_eq!(world.hub.about().notices.as_deref(), Some("shown"));
    assert!(world.look(&mut telling).is_empty());

    let mut telling = world.begin();
    assert!(world.look(&mut telling).is_empty());
    assert!(world.reads(&mut telling, 70).is_empty());
    let told = ["7-day usage hit 93% (threshold 75%)."];
    assert_eq!(world.reads(&mut telling, 93), told);
    assert_eq!(world.notifier.showing().len(), 1);
    assert_eq!(world.log(), [""; 0]);
}

#[test]
fn it_is_off_until_somebody_turns_it_on_and_then_tells_of_what_comes() {
    let world = World::silent();
    world.hub.has_read_all();
    world.set(alert("week"), json!({ "on": true, "at": [50, 75, 90] }));
    let mut telling = world.begin();
    assert!(world.reads(&mut telling, 40).is_empty());
    assert!(world.reads(&mut telling, 60).is_empty());
    assert_eq!(world.hub.about().notices, None);

    world.set(SettingName::AlertsOn, json!(true));
    assert!(world.reads(&mut telling, 80).is_empty());
    assert_eq!(world.reads(&mut telling, 90).len(), 1);
    assert_eq!(world.notifier.showing().len(), 1);

    // Off again, it takes back what can be seen.
    world.set(SettingName::AlertsOn, json!(false));
    assert!(world.look(&mut telling).is_empty());
    assert!(world.notifier.showing().is_empty());
    assert_eq!(*telling.memory(), Memory::default());
    world.reads(&mut telling, 10);
    world.set(SettingName::AlertsOn, json!(null));
    world.reads(&mut telling, 60);
    world.set(SettingName::AlertsOn, json!(true));
    assert!(world.reads(&mut world.begin(), 80).is_empty());
}

#[test]
fn a_long_history_is_no_news() {
    let world = World::silent();
    world.set(SettingName::AlertsOn, json!(true));
    world.set(alert("week"), json!({ "on": true, "at": [50, 75, 90] }));
    let cost = json!({ "on": true, "usd": 10 });
    world.set(SettingName::AlertDayCost, cost);
    let mut telling = world.begin();
    for (nth, percent) in [40, 60, 80].into_iter().enumerate() {
        world.store([request(&world, &format!("r{nth}"), 5)]);
        assert!(world.reads(&mut telling, percent).is_empty());
    }
    world.hub.has_read_all();
    assert!(world.look(&mut telling).is_empty());
    assert!(world.reads(&mut telling, 85).is_empty());
    assert_eq!(world.reads(&mut telling, 91).len(), 1);
}

#[test]
fn its_buttons_do_what_they_say() {
    let world = World::new();
    let mut telling = world.begin();
    world.reads(&mut telling, 70);
    world.reads(&mut telling, 76);
    let id = world.notifier.showing()[0].id.clone();
    world.notifier.press(Pressed::Open, &id);
    assert_eq!(world.opened.load(Ordering::Relaxed), 1);

    world.notifier.press(Pressed::Mute, "another");
    world.writing(|| world.notifier.press(Pressed::Mute, &id));
    let until = NOW + 50 * HOUR_MS + MINUTE;
    assert_eq!(world.holds(&muted()), Some(json!(until)));
    assert!(world.reads(&mut telling, 91).is_empty());

    // Before its time. Nobody else is there to say whose doing it was.
    world.reads(&mut telling, 0);
    let told = world.reads(&mut telling, 0);
    assert!(told[0].starts_with("Usage went from 91% to 0%"), "{told:?}");
    world.writing(|| ()); // what nobody waits for
    assert_eq!(world.holds(&muted()), None);
    assert_eq!(world.reads(&mut telling, 80).len(), 1);
}

/// With another account that was not reset, this one used a reset of its own.
#[test]
fn the_other_accounts_say_whose_doing_a_reset_was() {
    let told = |levels: [(u32, u32); 4]| {
        let world = World::new();
        let mut telling = world.begin();
        let mut told = vec![];
        for (percent, other) in levels {
            world.store([world.week("globex", other)]);
            told.extend(world.reads(&mut telling, percent));
        }
        told
    };
    assert_eq!(told([(60, 40), (0, 41), (0, 41), (1, 42)]), [""; 0]);
    let both = told([(60, 40), (0, 0), (0, 0), (1, 1)]);
    assert_eq!(both.len(), 1);
    assert!(
        both[0].starts_with("Maker appears to have reset limits ahead"),
        "{both:?}"
    );
}

#[test]
fn a_notice_goes_at_the_reset_though_nobody_writes_anything() {
    let world = World::new();
    let mut telling = world.begin();
    world.reads(&mut telling, 70);
    world.wait(50 * HOUR_MS - 30 * MINUTE);
    world.reads(&mut telling, 80);
    assert_eq!(world.notifier.showing().len(), 1);
    let most = world.writing(|| telling.look());
    let left = NOW + 50 * HOUR_MS + MINUTE - world.clock.now().0;
    assert_eq!(most, Duration::from_millis(left as u64));
    world.wait(left);
    assert!(world.look(&mut telling).is_empty());
    assert!(world.notifier.showing().is_empty());
}

#[test]
fn a_day_is_summed_up_at_its_hour_though_nobody_writes_anything() {
    let world = World::new();
    let summary = json!({ "on": true, "hour": 13 });
    world.set(SettingName::AlertDaySummary, summary);
    let cost = json!({ "on": true, "usd": 10 });
    world.set(SettingName::AlertDayCost, cost);
    let mut telling = world.begin();
    world.look(&mut telling);
    world.store([request(&world, "r1", 12)]);
    let posted = world.look(&mut telling);
    assert_eq!(posted.len(), 1);
    assert_eq!(
        posted[0].body,
        "Today's cost reached $12.00 (threshold $10.00)."
    );
    world.wait(55 * MINUTE);
    let most = world.writing(|| telling.look());
    assert_eq!(most, Duration::from_secs(5 * 60));
    world.wait(5 * MINUTE);
    let posted = world.look(&mut telling);
    assert_eq!(posted.len(), 1);
    assert_eq!(posted[0].body, "$12.00 today on model-a.");
    assert!(world.look(&mut telling).is_empty());
    assert_eq!(world.writing(|| telling.look()), AT_LEAST_EVERY);
}

#[test]
fn a_project_is_told_of_by_its_name_and_a_rule_by_its_account() {
    let world = World::new();
    let mut telling = world.begin();
    world.look(&mut telling);
    world.store([request(&world, "r1", 3)]);
    let known = pacer_engine::KnownProjects::read(world.store.as_ref()).unwrap();
    let project = known.projects.all().keys().next().unwrap().clone();
    let budget = SettingName::ProjectBudget(project);
    let value = json!({ "on": true, "day_usd": 5, "week_usd": 50 });
    world.set(budget.clone(), value.clone());
    let rule = json!({ "name": "Busy", "metric": "day_tokens", "above": 6, "on": true });
    world.set(SettingName::AlertRule("r1".into()), rule);
    assert!(world.look(&mut telling).is_empty());
    world.wait(MINUTE);
    world.store([request(&world, "r2", 4)]);
    let posted = world.look(&mut telling);
    let told: Vec<_> = posted.iter().map(|it| (&*it.title, &*it.body)).collect();
    assert_eq!(
        told,
        [
            (
                "Pacer project budget",
                "app daily budget reached $7.00 (limit $5.00)."
            ),
            (
                "Pacer alert: Busy",
                "Today's uncached tokens reached 7 (threshold 6)."
            )
        ]
    );
    // One that is off says nothing.
    world.wait(24 * HOUR_MS);
    let mut off = value;
    off["on"] = json!(false);
    world.set(budget, off);
    world.store([request(&world, "r3", 9)]);
    assert_eq!(world.look(&mut telling).len(), 1);
}

/// The server only numbers a limit in the answer to another model, and names it when it is
/// asked for all of them.
#[test]
fn what_was_said_of_a_number_holds_for_the_name() {
    let world = World::new();
    let (number, name) = ("week|264d05e766ec|", "week|Saga|");
    world.set(alert(number), json!({ "on": true, "at": [50] }));
    let read = |what: &str, percent: u32, more: Value| {
        world.wait(MINUTE);
        let mut reading = json!({ "at": world.clock.now().0, "account": "maker/acme",
            "window": "week", "scope": "model", "scope_of": what,
            "fraction": f64::from(percent) / 100.0, "resets": NOW + 50 * HOUR_MS });
        let more = more.as_object().unwrap().clone();
        reading.as_object_mut().unwrap().extend(more);
        world.store([limit(reading)]);
    };
    let is_number = json!({ "scope_is_number": true, "label": "model-saga-5" });
    let mut telling = world.begin();
    read("264d05e766ec", 40, is_number.clone());
    assert!(world.look(&mut telling).is_empty());
    read("Saga", 60, json!({ "source": "poll", "label": "Saga" }));
    let posted = world.look(&mut telling);
    assert_eq!(posted.len(), 1);
    assert_eq!(posted[0].body, "Saga usage hit 60% (threshold 50%).");
    // It was told of already, by whatever name.
    world.set(alert(name), json!({ "on": true, "at": [50, 70] }));
    read("264d05e766ec", 65, is_number);
    assert!(world.look(&mut world.begin()).is_empty());
    let agent = ProviderId::new("agent-a");
    assert_eq!(telling.memory().names(&agent).collect::<Vec<_>>(), [name]);
}

/// Right after a reset a session tells of the next window by its number, minutes before somebody
/// lists it by its name. That is the reset of the limit that was told of, once.
#[test]
fn a_reset_that_only_the_number_tells_of_is_told_of_once() {
    let world = World::new();
    world.set(alert("week|Saga|"), json!({ "on": true, "at": [50] }));
    world.set(SettingName::AlertReset, json!({ "on": true }));
    let read = |what: &str, percent: u32, resets: i64, more: Value| {
        world.wait(MINUTE);
        let mut reading = json!({ "at": world.clock.now().0, "account": "maker/acme",
            "window": "week", "scope": "model", "scope_of": what,
            "fraction": f64::from(percent) / 100.0, "resets": resets });
        let more = more.as_object().unwrap().clone();
        reading.as_object_mut().unwrap().extend(more);
        world.store([limit(reading)]);
    };
    let number = "264d05e766ec";
    let is_number = || json!({ "scope_is_number": true, "label": "model-saga-5" });
    let is_name = || json!({ "source": "poll", "label": "Saga" });
    let bodies = |telling: &mut Telling| -> Vec<String> {
        let posted = world.look(telling);
        posted.into_iter().map(|it| it.body).collect()
    };
    let mut telling = world.begin();
    let mut ends = NOW + 10 * MINUTE;
    read(number, 40, ends, is_number());
    assert!(bodies(&mut telling).is_empty());
    for is_number_first in [true, false] {
        read("Saga", 72, ends, is_name());
        assert_eq!(
            bodies(&mut telling),
            ["Saga usage hit 72% (threshold 50%)."]
        );
        world.wait(ends - world.clock.now().0);
        assert!(bodies(&mut telling).is_empty());
        ends += WEEK;
        let both = [(number, is_number()), ("Saga", is_name())];
        let mut both = both.into_iter().collect::<Vec<_>>();
        if !is_number_first {
            both.reverse();
        }
        for (nth, (what, more)) in both.into_iter().enumerate() {
            read(what, 0, ends, more);
            let told = bodies(&mut telling);
            assert_eq!(told.len(), usize::from(nth == 0), "{what}: {told:?}");
            assert!(told.iter().all(|it| it.starts_with("You're back to 0%.")));
        }
    }
}

/// The server refuses in the first minutes of a window, and says no level (#899): nobody read
/// that it is full, and it is not told of as if. The next level is the reset of what was told of.
#[test]
fn a_refusal_right_after_a_reset_is_no_level() {
    for (percent, is_dated) in [(72, false), (99, false), (72, true), (99, true)] {
        let world = World::new();
        world.set(alert("week"), json!({ "on": true, "at": [50, 100] }));
        world.set(SettingName::AlertReset, json!({ "on": true }));
        world.set(SettingName::AlertEarlyReset, json!({ "on": true }));
        let mut telling = world.begin();
        let mut hears = |more: Value| -> Vec<String> {
            let mut reading = json!({ "at": world.clock.now().0, "account": "maker/acme",
                "window": "week", "scope": "account" });
            let more = more.as_object().unwrap().clone();
            reading.as_object_mut().unwrap().extend(more);
            world.store([limit(reading)]);
            let posted = world.look(&mut telling);
            world.wait(5 * MINUTE);
            posted.into_iter().map(|it| it.body).collect()
        };
        let ends = NOW + 11 * MINUTE;
        assert!(hears(json!({ "fraction": 0.4, "resets": ends })).is_empty());
        let level = f64::from(percent) / 100.0;
        let told = hears(json!({ "fraction": level, "resets": ends }));
        assert_eq!(told.len(), 1, "{told:?}");
        world.wait(5 * MINUTE);
        let mut refused = json!({ "refusing": true });
        if is_dated {
            refused["resets"] = json!(ends + WEEK);
        }
        assert_eq!(hears(refused), [""; 0], "{percent} {is_dated}");
        let went_through = json!({ "refusing": false, "fraction": 0.01, "resets": ends + WEEK });
        let told = hears(went_through.clone());
        assert_eq!(told, ["You're back to 1%. Next reset in 7 days."]);
        for _ in 0..3 {
            assert_eq!(hears(went_through.clone()), [""; 0], "{percent} {is_dated}");
        }
    }
}

/// A limit that counts Saga and another model together has a number and a share of its own. A
/// rule for Saga says nothing of it: not where both end together, and not where the week of Saga
/// has just been reset.
#[test]
fn the_limit_of_a_few_models_is_not_told_of_as_that_of_one() {
    let world = World::new();
    world.set(alert("week|Saga|"), json!({ "on": true, "at": [50, 80] }));
    world.set(SettingName::AlertReset, json!({ "on": true }));
    let read = |what: &str, percent: u32, resets: i64, more: Value| {
        world.wait(MINUTE);
        let mut reading = json!({ "at": world.clock.now().0, "account": "maker/acme",
            "window": "week", "scope": "model", "scope_of": what,
            "fraction": f64::from(percent) / 100.0, "resets": resets });
        let more = more.as_object().unwrap().clone();
        reading.as_object_mut().unwrap().extend(more);
        world.store([limit(reading)]);
    };
    let of = |model: &str| json!({ "scope_is_number": true, "label": model });
    let is_name = || json!({ "source": "poll", "label": "Saga" });
    let mut telling = world.begin();
    let mut bodies = || -> Vec<String> {
        let posted = world.look(&mut telling);
        posted.into_iter().map(|it| it.body).collect()
    };
    let nothing: [&str; 0] = [];
    let ends = NOW + 10 * MINUTE;
    read("9a31f0aa", 85, ends, of("model-ode-5"));
    read("9a31f0aa", 85, ends, of("model-saga-6"));
    read("Saga", 40, ends, is_name());
    assert_eq!(bodies(), nothing);
    read("9a31f0aa", 86, ends, of("model-saga-6"));
    assert_eq!(bodies(), nothing);
    read("Saga", 72, ends, is_name());
    assert_eq!(bodies(), ["Saga usage hit 72% (threshold 50%)."]);
    // Another, which nobody has seen with a second model yet. Its week began days before.
    world.wait(ends - world.clock.now().0);
    read("0c77d1e2", 89, NOW + 3 * 24 * HOUR_MS, of("model-saga-6"));
    assert_eq!(bodies(), nothing);
    read("Saga", 0, ends + WEEK, is_name());
    let told = bodies();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].starts_with("You're back to 0%."), "{told:?}");
}

#[test]
fn where_nothing_can_be_shown_the_log_says_so_once() {
    let world = World::new();
    let mut telling = world.begin();
    world.reads(&mut telling, 40);
    world.notifier.refuse(Some(PlatformError::Denied));
    world.reads(&mut telling, 80);
    world.reads(&mut telling, 95);
    let said = world.log();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].starts_with("A notice is not shown: "));
    assert_eq!(world.hub.about().notices.as_deref(), Some("refused"));
    let nowhere = PlatformError::Unavailable("there is no screen");
    world.notifier.refuse(Some(nowhere));
    world.reads(&mut telling, 96);
    assert_eq!(world.hub.about().notices.as_deref(), Some("nowhere"));
}

/// The thread itself, with the one that writes.
#[test]
fn it_tells_by_itself() {
    let world = World::new();
    world.writing(|| {
        let opened = Arc::clone(&world.opened);
        let with = Alerting {
            notifier: world.notifier.clone(),
            open: Box::new(move || {
                opened.fetch_add(1, Ordering::Relaxed);
            }),
            every: Duration::ZERO,
        };
        say_alerts(with, &world.hub).unwrap();
        let until = |is_so: &dyn Fn() -> bool| {
            for _ in 0..5000 {
                if is_so() {
                    return;
                }
                world.hub.bell.pause(Duration::from_millis(1));
            }
            panic!("it took too long");
        };
        until(&|| world.hub.about().notices.is_some());
        world.store([world.week("acme", 40)]);
        // It has to have seen that first.
        let percent = |store: &MemoryStore| {
            let ledger = store.writer(WriterRole::Daemon).ok()?;
            let kept = ledger.checkpoints(&pacer_domain::SourceId::new(PART), None);
            let state = kept.ok()?.into_iter().next()?.state?;
            Some(String::from_utf8(state).ok()?.contains("40"))
        };
        until(&|| percent(&world.store) == Some(true));
        world.wait(MINUTE);
        world.store([world.week("acme", 80)]);
        until(&|| !world.notifier.showing().is_empty());
        world.hub.stop();
    });
}

#[test]
fn a_login_is_told_of_three_days_and_a_day_before_it_ends_and_once_it_is_signed_out() {
    let world = World::new();
    world.store([world.week("acme", 10)]);
    let mut telling = world.begin();
    let acme = |ends: i64, signed_out| pacer_domain::LoginEnd {
        account: AccountId::new("maker/acme"),
        ends: UtcMs(ends),
        renew: pacer_domain::Renew::Switcher(1),
        signed_out,
    };
    let told = |posted: Vec<Notice>| {
        let posted = posted.into_iter();
        posted
            .map(|it| format!("{}: {}", it.title, it.body))
            .collect::<Vec<_>>()
    };
    let day = 24 * HOUR_MS;
    // Nothing is judged of logins before anybody looked at them, and the first look only says
    // where they stand.
    assert!(world.look(&mut telling).is_empty());
    world.hub.logins_now(Some(vec![acme(NOW + 5 * day, false)]));
    assert_eq!(world.hub.times().logins, 1);
    assert!(world.look(&mut telling).is_empty());
    world.wait(2 * day + HOUR_MS);
    let soon = told(world.look(&mut telling));
    assert_eq!(soon.len(), 1, "{soon:?}");
    assert!(soon[0].contains("login ends in 3 days: Renew with `cswap login 1` before then."));
    assert!(world.look(&mut telling).is_empty());
    world.wait(2 * day);
    let ending = told(world.look(&mut telling));
    assert_eq!(ending.len(), 1, "{ending:?}");
    assert!(ending[0].contains("login ends in 23 hours: Renew with `cswap login 1` before then."));
    // It takes the place of the one before, once, also after a restart.
    assert_eq!(world.notifier.showing().len(), 1);
    assert!(world.look(&mut telling).is_empty());
    let mut telling = world.begin();
    assert!(world.look(&mut telling).is_empty());
    world.wait(day);
    world.hub.logins_now(Some(vec![acme(NOW + 5 * day, true)]));
    let out = told(world.look(&mut telling));
    assert_eq!(out.len(), 1, "{out:?}");
    assert!(
        out[0].ends_with(" signed out: Renew with `cswap login 1`."),
        "{out:?}"
    );
    assert_eq!(world.notifier.showing().len(), 1);
    assert!(world.look(&mut telling).is_empty());
    // While limits are off nothing is said of logins, and nothing is forgotten either.
    world.hub.logins_now(None);
    assert!(world.look(&mut telling).is_empty());
    world.hub.logins_now(Some(vec![acme(NOW + 5 * day, true)]));
    assert!(world.look(&mut telling).is_empty());
    assert_eq!(world.log(), [""; 0]);
}

#[test]
fn every_account_whose_login_ends_is_told_of_unless_alert_login_is_off() {
    let world = World::new();
    world.store([world.week("acme", 10)]);
    let mut telling = world.begin();
    let day = 24 * HOUR_MS;
    let end = |name: &str, ends: i64, renew, signed_out| pacer_domain::LoginEnd {
        account: AccountId::new(format!("maker/{name}")),
        ends: UtcMs(ends),
        renew,
        signed_out,
    };
    let told = |posted: Vec<Notice>| {
        let posted = posted.into_iter();
        posted
            .map(|it| format!("{}: {}", it.title, it.body))
            .collect::<Vec<_>>()
    };
    // acme is in use; globex was parked by claude-swap, and of it nothing is known but when its
    // login ends: no limit of it was read.
    let acme = end("acme", NOW + 20 * day, pacer_domain::Renew::Agent, false);
    let swap = pacer_domain::Renew::Switcher(2);
    let globex = |signed_out| end("globex", NOW + 4 * day, swap, signed_out);
    world
        .hub
        .logins_now(Some(vec![acme.clone(), globex(false)]));
    assert!(world.look(&mut telling).is_empty());
    world.wait(day + HOUR_MS);
    let ending = told(world.look(&mut telling));
    assert_eq!(ending.len(), 1, "{ending:?}");
    assert!(
        ending[0].contains("login ends in 3 days: Renew with `cswap login 2` before then."),
        "{ending:?}"
    );
    assert_eq!(world.notifier.showing().len(), 1);
    // Off: what is shown is taken back, and nothing more is said.
    world.set(SettingName::AlertLogin, json!({ "on": false }));
    assert!(world.look(&mut telling).is_empty());
    assert!(world.notifier.showing().is_empty());
    world.wait(day);
    world.hub.logins_now(Some(vec![acme, globex(true)]));
    assert!(world.look(&mut telling).is_empty());
    assert!(world.notifier.showing().is_empty());
    assert_eq!(world.log(), [""; 0]);
}
