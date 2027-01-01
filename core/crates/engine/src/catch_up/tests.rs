use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use pacer_domain::{UtcMs, WriterId};
use pacer_ports::testing::{FlatRules, ManualClock};
use pacer_ports::{Batch, Checkpoint, Dim, UsageSource, Views, Wake};

use super::*;
use crate::testing::{HOUR, Machine, NOON, request};
use crate::usage::{Question, usage};

fn requests(machine: &Machine) -> u64 {
    let everything = Question {
        days: None,
        grain: pacer_ports::Grain::Whole,
        zone: pacer_domain::Zone::utc(),
        by: vec![Dim::Model],
        only: vec![],
    };
    usage(&machine.store, &everything).unwrap().total.requests
}

/// A source that always ends in the same way, after handing something over.
struct Ends(Vec<Batch>, Result<Pass, SourceError>);

impl UsageSource for Ends {
    fn id(&self) -> SourceId {
        SourceId::new("ends")
    }
    fn wake(&self) -> Wake {
        Wake::Changes(vec![PathBuf::from("/w/acme/log")])
    }
    fn catch_up(
        &self,
        _: Option<&[PathBuf]>,
        _: &[Checkpoint],
        out: &mut dyn FnMut(Batch) -> Result<(), Stop>,
    ) -> Result<Pass, SourceError> {
        for batch in &self.0 {
            out(batch.clone())?;
        }
        self.1.clone()
    }
}

#[test]
fn each_source_goes_on_from_where_it_stopped() {
    let mut machine = Machine::new();
    let (one, two) = (
        request("r1", NOON, "model-a", "/w/acme"),
        request("r2", NOON + HOUR, "model-b", "/w/acme"),
    );
    machine.agent_did(&[std::slice::from_ref(&one)]);
    let fresh = machine.catch_up();
    assert_eq!(fresh.state, State::CaughtUp);
    assert_eq!(fresh.sources[0].outcome, Ok(Pass::default()));
    assert_eq!(requests(&machine), 1);

    let before = machine.store.revision().unwrap();
    machine.catch_up();
    assert_eq!(machine.store.revision().unwrap(), before);

    machine.agent_did(&[&[one], &[two]]);
    let mut seen = Vec::new();
    machine
        .engine()
        .catch_up(&machine.work(), &mut |progress| seen.push(progress));
    assert_eq!(requests(&machine), 2);
    // Only what is new was read.
    let first = Progress::Reading {
        requests: 1,
        files: None,
    };
    assert_eq!(seen[0], first);
}

#[test]
fn a_source_that_fails_is_reported_and_keeps_no_other_from_being_read() {
    let mut machine = Machine::new();
    machine.agent_did(&[&[request("r1", NOON, "model-a", "/w/acme")]]);
    let broken = SourceError::Failed {
        what: "reading",
        code: Some(5),
    };
    machine.agents[0]
        .sources
        .insert(0, Arc::new(Ends(vec![], Err(broken.clone()))));
    let fresh = machine.catch_up();
    assert_eq!(fresh.state, State::CaughtUp);
    let outcomes: Vec<_> = fresh.sources.iter().map(|it| it.outcome.clone()).collect();
    assert_eq!(outcomes, [Err(broken), Ok(Pass::default())]);
    assert_eq!(requests(&machine), 1);
}

#[test]
fn what_the_store_refuses_is_said_and_the_next_source_still_read() {
    let mut machine = Machine::new();
    machine.agent_did(&[&[request("r1", NOON, "model-a", "/w/acme")]]);
    // From before 1970, so the store takes none of its batch.
    let wrong = Batch {
        facts: vec![request("r2", -1, "model-a", "/w/acme").into()],
        ..Batch::default()
    };
    let source = Ends(vec![wrong], Ok(Pass::default()));
    machine.agents[0].sources.insert(0, Arc::new(source));
    let fresh = machine.catch_up();
    assert!(matches!(
        fresh.state,
        State::NotStored(StoreError::Invalid(_))
    ));
    assert_eq!(fresh.sources[0].outcome, Err(SourceError::Stopped));
    assert_eq!(requests(&machine), 1);
}

#[test]
fn whoever_writes_is_waited_for_but_not_forever() {
    let mut machine = Machine::new();
    machine.agent_did(&[&[request("r1", NOON, "model-a", "/w/acme")]]);
    let held = machine.store.writer(WriterRole::Daemon).unwrap();
    assert_eq!(machine.catch_up().state, State::Daemon);
    drop(held);
    let before = machine.clock.now();
    let held = machine.store.writer(WriterRole::Command).unwrap();
    let mut waited = 0;
    let fresh = machine.engine().catch_up(&machine.work(), &mut |progress| {
        assert_eq!(progress, Progress::Waiting);
        waited += 1;
    });
    assert_eq!(fresh.state, State::OtherCommand);
    assert_eq!(waited, 40);
    assert_eq!(machine.clock.now(), UtcMs(before.0 + 2000));
    drop(held);
    let before = machine.clock.now();

    /// The other command is done the third time somebody asks.
    struct LetsGo<'a>(Mutex<Vec<Box<dyn Ledger + 'a>>>, &'a ManualClock, i64);
    impl Clock for LetsGo<'_> {
        fn now(&self) -> UtcMs {
            self.1.now()
        }
        fn sleep(&self, time: Duration) {
            self.1.sleep(time);
            if self.1.now() >= UtcMs(self.2) {
                self.0.lock().unwrap().clear();
            }
        }
    }
    let held = machine.store.writer(WriterRole::Command).unwrap();
    let clock = LetsGo(Mutex::new(vec![held]), &machine.clock, before.0 + 150);
    let engine = Engine {
        clock: &clock,
        ..machine.engine()
    };
    let fresh = engine.catch_up(&machine.work(), &mut |_| {});
    assert_eq!(fresh.state, State::CaughtUp);
    assert_eq!(requests(&machine), 1);
}

/// Who keeps the windows that are over has to look again from that end on.
#[test]
fn a_reading_says_from_which_end_on_windows_are_others() {
    let machine = Machine::new();
    let reading = |at: i64, resets: Option<i64>| {
        let reading = serde_json::json!({ "provider": "agent", "writer": machine.store.id(),
            "at": at, "source": "plugin", "account": "maker/acme", "window": "week",
            "window_kind": "fixed", "scope": "account", "fraction": 0.5, "resets": resets });
        Batch {
            facts: vec![Fact::Limit(serde_json::from_value(reading).unwrap())],
            ..Batch::default()
        }
    };
    let ends = |pushed: &[Batch]| {
        let work = Work {
            pushed,
            ..machine.work()
        };
        machine.engine().catch_up(&work, &mut |_| {}).news.ends
    };
    let (open, over) = (NOON + HOUR, NOON - 24 * HOUR);
    let all = [
        reading(NOON, Some(open)),
        reading(over - HOUR, Some(over)),
        reading(NOON + 1, None),
    ];
    assert_eq!(ends(&all), Some(UtcMs(over)));
    assert_eq!(ends(&[reading(NOON + 2, Some(open))]), Some(UtcMs(open)));
    assert_eq!(ends(&[reading(NOON + 3, None)]), None);
    // Read again and found as they were, they change no window.
    assert_eq!(ends(&all), None);
}

/// A total is counted where the work it covers began: so far back it reaches, though it was
/// said days later.
#[test]
fn a_total_reaches_back_to_where_it_is_counted() {
    const DAY: i64 = 24 * HOUR;
    let total = |from: Option<i64>| {
        let mut total = serde_json::json!({ "provider": "agent-a", "writer": "w1",
            "source": "telemetry", "reader": 1, "at": NOON, "output": 10 });
        if let Some(from) = from {
            total["from"] = from.into();
        }
        Fact::Total(serde_json::from_value(total).unwrap())
    };
    let reach = |fact: Fact| note(&[fact], &mut Named::default()).reach.used;
    assert_eq!(
        reach(total(Some(NOON - 3 * DAY))),
        Some(UtcMs(NOON - 3 * DAY))
    );
    assert_eq!(reach(total(None)), Some(UtcMs(NOON)));
}

/// A short history is counted anew in one step. Whoever shows it has to hear of that too.
#[test]
fn it_is_news_that_everything_costs_something_else() {
    let mut machine = Machine::new();
    machine.agent_did(&[&[request("r1", NOON, "model-a", "/w/acme")]]);
    machine.catch_up();
    let news = machine.catch_up().news;
    assert_eq!((news.topics.len(), news.oldest, news.ends), (0, None, None));

    machine.rules.nano_per_token += 1;
    let news = machine.catch_up().news;
    assert!(news.topics.contains(&Topic::Usage) && news.topics.contains(&Topic::Sessions));
    assert_eq!(news.oldest, Some(UtcMs(i64::MIN)));
}

#[test]
fn new_prices_are_worked_out_before_anything_is_added() {
    let mut machine = Machine::new();
    let one = request("r1", NOON, "model-a", "/w/acme");
    machine.agent_did(&[std::slice::from_ref(&one)]);
    machine.catch_up();

    machine.rules = FlatRules {
        nano_per_token: 100,
        ..machine.rules
    };
    machine.agent_did(&[&[one], &[request("r2", NOON, "model-a", "/w/acme")]]);
    assert_eq!(machine.catch_up().state, State::CaughtUp);
    let rows = machine.store.usage(&pacer_ports::UsageQuery {
        filter: pacer_ports::Filter::default(),
        span: None,
        grain: pacer_ports::Grain::Whole,
        zone: pacer_domain::Zone::utc(),
        by: vec![],
        ..pacer_ports::UsageQuery::default()
    });
    assert_eq!(rows.unwrap().value[0].usage.cost.all().0, 2 * 15 * 100);
}

#[test]
fn what_agents_send_is_stored_with_the_rest() {
    let mut machine = Machine::new();
    let mut written = request("r1", NOON, "model-a", "/w/acme");
    machine.agent_did(&[std::slice::from_ref(&written)]);
    written.writer = machine.store.id().clone();
    let pushed = |id: &str| {
        let mut pushed = request(id, NOON + 10, "model-a", "");
        pushed.writer = machine.store.id().clone();
        pushed.source = SourceId::new("telemetry");
        pushed.folder = None;
        Fact::from(pushed)
    };
    let pushed = [Batch {
        facts: vec![pushed("r1"), pushed("r2")],
        ..Batch::default()
    }];
    let work = Work {
        pushed: &pushed,
        ..machine.work()
    };
    // Again and again, as after it could not be stored, and in both orders.
    let fresh = machine.engine().catch_up(&work, &mut |_| {});
    assert_eq!(fresh.state, State::CaughtUp);
    assert_eq!(fresh.news.oldest, Some(UtcMs(NOON)));
    assert_eq!(requests(&machine), 2);
    let fresh = machine.engine().catch_up(&work, &mut |_| {});
    assert!(fresh.news.topics.is_empty());
    // Found as they were: they changed no day.
    assert_eq!(fresh.news.oldest, None);
    assert_eq!(requests(&machine), 2);

    // While another writes, nothing is stored and nothing is lost.
    let busy = machine.store.writer(WriterRole::Command).unwrap();
    let work = Work {
        patience: Duration::ZERO,
        ..work
    };
    let fresh = machine.engine().catch_up(&work, &mut |_| {});
    assert_eq!(fresh.state, State::OtherCommand);
    drop(busy);
}

/// A catch-up that is turned away says where the store stands, never revision 0: whoever keeps
/// answers would go back to 0 and take it for another process's write.
#[test]
fn a_catch_up_another_command_holds_off_says_the_revision_it_found() {
    let mut machine = Machine::new();
    machine.agent_did(&[&[request("r1", NOON, "model-a", "/w/acme")]]);
    machine.catch_up();
    let at = machine.store.revision().unwrap();
    assert!(at > Revision::default());
    let held = machine.store.writer(WriterRole::Command).unwrap();
    let work = Work {
        patience: Duration::ZERO,
        ..machine.work()
    };
    let fresh = machine.engine().catch_up(&work, &mut |_| {});
    assert_eq!(fresh.state, State::OtherCommand);
    assert_eq!((fresh.news.from, fresh.news.to), (at, at));
    assert!(fresh.news.topics.is_empty());
    drop(held);
    let held = machine.store.writer(WriterRole::Daemon).unwrap();
    let fresh = machine.engine().catch_up(&work, &mut |_| {});
    assert_eq!(fresh.state, State::Daemon);
    assert_eq!((fresh.news.from, fresh.news.to), (at, at));
    drop(held);
}

/// `batches` batches of `size` requests each, named by their number.
fn history(machine: &Machine, batches: usize, size: usize) -> Vec<Batch> {
    let batch = |nth: usize| Batch {
        facts: (0..size)
            .map(|n| {
                let at = NOON + (nth * size + n) as i64;
                let mut request = request(&format!("r{nth}-{n}"), at, "model-a", "/w/acme");
                request.writer = machine.store.id().clone();
                request.into()
            })
            .collect(),
        checkpoints: vec![Checkpoint {
            source: SourceId::new("ends"),
            item: "/w/acme/log".to_owned(),
            state: Some(nth.to_string().into_bytes()),
        }],
        ..Batch::default()
    };
    (0..batches).map(batch).collect()
}

/// Where the source "ends" stopped reading, as the store has it.
fn stopped_at(machine: &Machine) -> Option<String> {
    let ledger = machine.store.writer(WriterRole::Command).unwrap();
    let found = ledger.checkpoints(&SourceId::new("ends"), None).unwrap();
    found
        .first()
        .and_then(|it| it.state.clone())
        .map(|it| String::from_utf8(it).unwrap())
}

/// Each commit of a long history writes every page it changes, and requests are filed by their
/// hash: one commit for many batches changes each page once.
#[test]
fn a_long_history_is_stored_in_few_commits() {
    let mut machine = Machine::new();
    let wait = TOGETHER / PART_OF_MUCH;
    let source = Ends(
        history(&machine, wait + 3, PART_OF_MUCH),
        Ok(Pass::default()),
    );
    machine.agents[0].sources = vec![Arc::new(source)];
    let mut stored = Vec::new();
    let fresh = machine.engine().catch_up(&machine.work(), &mut |progress| {
        if matches!(progress, Progress::Reading { .. }) {
            stored.push(machine.store.revision().unwrap());
        }
    });
    assert_eq!(fresh.state, State::CaughtUp);
    // Nothing until so many are read, then all of them at once, and the rest at the end.
    let first = stored[0];
    assert!(stored[..wait].iter().all(|at| *at == first), "{stored:?}");
    assert!(stored[wait..].iter().all(|at| *at == stored[wait]));
    assert!(stored[wait] > first);
    assert_eq!(requests(&machine), ((wait + 3) * PART_OF_MUCH) as u64);
    // Of two places where one file stopped, the later one counts, as it did one commit later.
    assert_eq!(
        stopped_at(&machine).as_deref(),
        Some(&*(wait + 2).to_string())
    );
    assert_eq!(fresh.news.oldest, Some(UtcMs(NOON)));
}

/// What agents do while Pacer watches comes by the few, and somebody may wait for it. What is
/// the only copy goes in at once too, as whoever gave it deletes it then.
#[test]
fn what_is_new_and_what_is_the_only_copy_never_wait() {
    let mut machine = Machine::new();
    let mut batches = history(&machine, 3, PART_OF_MUCH);
    batches[1].only_copy = true;
    let mut few = history(&machine, 5, 2);
    batches.push(few.pop().unwrap());
    batches.insert(1, few.pop().unwrap());
    let source = Ends(batches, Ok(Pass::default()));
    machine.agents[0].sources = vec![Arc::new(source)];
    let mut stored = Vec::new();
    machine.engine().catch_up(&machine.work(), &mut |progress| {
        if matches!(progress, Progress::Reading { .. }) {
            stored.push(requests(&machine));
        }
    });
    // Each was stored before the next was read, and what waited before it.
    let size = PART_OF_MUCH as u64;
    assert_eq!(stored, [0, 0, size + 2, 2 * size + 2, 2 * size + 2]);
    assert_eq!(requests(&machine), 3 * size + 4);
}

/// What an agent sends by itself is in its transcript too, and both are the same rows: they are
/// stored at once, where only what changed is looked at.
#[test]
fn what_was_sent_is_stored_with_the_first_few_things_that_changed() {
    // How many requests came with each commit.
    let commits = |read: fn(&Machine) -> Vec<Batch>, changed: Option<&[PathBuf]>, stops: bool| {
        let mut machine = Machine::new();
        let source = Ends(read(&machine), Ok(Pass::default()));
        machine.agents[0].sources = vec![Arc::new(source)];
        let mut sent = request("sent", NOON - 10, "model-a", "/w/acme");
        sent.writer = machine.store.id().clone();
        let pushed = [Batch {
            facts: vec![sent.into()],
            only_copy: true,
            ..Batch::default()
        }];
        let stopping = AtomicBool::new(false);
        let work = Work {
            pushed: &pushed,
            stopping: &stopping,
            changed,
            ..machine.work()
        };
        let fresh = machine.engine().catch_up(&work, &mut |progress| {
            if matches!(progress, Progress::Reading { .. }) {
                stopping.store(stops, Ordering::Relaxed);
            }
        });
        // Whatever it came in with, the first day that changed is its own.
        assert_eq!(fresh.news.oldest, Some(UtcMs(NOON - 10)));
        std::mem::take(&mut *machine.store.taken.lock().unwrap())
    };
    let log = [PathBuf::from("/w/acme/log")];
    let changed = Some(&log[..]);
    let few = |it: &Machine| history(it, 2, 3);
    assert_eq!(commits(few, changed, false), [4, 3]);
    let only_copies = |it: &Machine| {
        let mut all = history(it, 2, 3);
        all.iter_mut().for_each(|batch| batch.only_copy = true);
        all
    };
    assert_eq!(commits(only_copies, changed, false), [4, 3]);

    // Before a part of a long history, which waits for more of it.
    let long = |it: &Machine| history(it, 2, PART_OF_MUCH);
    assert_eq!(commits(long, changed, false), [1, 2 * PART_OF_MUCH]);
    // Before a look at everything, which takes longer.
    assert_eq!(commits(few, None, false), [1, 3, 3]);
    // Where nothing was read, or that was stopped, or the store refuses it.
    assert_eq!(commits(|_| vec![], changed, false), [1]);
    assert_eq!(commits(few, changed, true), [1]);
    let refused = |it: &Machine| {
        let mut all = history(it, 1, 3);
        let mut odd = request("odd", NOON, "model-a", "/w/acme");
        odd.writer = WriterId::new("");
        all[0].facts.push(odd.into());
        all
    };
    assert_eq!(commits(refused, changed, false), [1]);
}

/// A source with nothing new, that looks how many batches with requests were stored before it
/// was asked.
struct Looks {
    taken: Arc<Mutex<Vec<usize>>>,
    found: Mutex<Vec<usize>>,
}

impl UsageSource for Looks {
    fn id(&self) -> SourceId {
        SourceId::new("looks")
    }
    fn wake(&self) -> Wake {
        Wake::Changes(vec![PathBuf::from("/w/acme/log")])
    }
    fn catch_up(
        &self,
        _: Option<&[PathBuf]>,
        _: &[Checkpoint],
        _: &mut dyn FnMut(Batch) -> Result<(), Stop>,
    ) -> Result<Pass, SourceError> {
        let stored = self.taken.lock().unwrap().len();
        self.found.lock().unwrap().push(stored);
        Ok(Pass::default())
    }
}

/// The gate reads limits and logins from the store, and who ends may have no time left to read
/// anything: a slow disk, or one that does not answer, is in the way of neither.
#[test]
fn what_cannot_wait_is_stored_before_anything_is_read() {
    let is_first = |more: Option<Fact>, stops: bool| {
        let mut machine = Machine::new();
        let source = Arc::new(Looks {
            taken: machine.store.taken.clone(),
            found: Mutex::default(),
        });
        machine.agents[0].sources = vec![source.clone()];
        let mut sent = request("sent", NOON, "model-a", "/w/acme");
        sent.writer = machine.store.id().clone();
        let pushed = [Batch {
            facts: [Fact::from(sent)].into_iter().chain(more).collect(),
            only_copy: true,
            ..Batch::default()
        }];
        let changed = [PathBuf::from("/w/acme/log")];
        let stopping = AtomicBool::new(stops);
        let work = Work {
            pushed: &pushed,
            stopping: &stopping,
            changed: Some(&changed),
            ..machine.work()
        };
        machine.engine().catch_up(&work, &mut |_| {});
        // Early or late, it is stored.
        assert_eq!(*machine.store.taken.lock().unwrap(), [1]);
        let found = source.found.lock().unwrap().clone();
        assert_eq!(found.len(), 1);
        found == [1]
    };
    let fact = |json: serde_json::Value| -> Fact {
        match json.get("window") {
            Some(_) => Fact::Limit(serde_json::from_value(json).unwrap()),
            None => Fact::Account(serde_json::from_value(json).unwrap()),
        }
    };
    let reading = fact(
        serde_json::json!({ "provider": "agent-a", "writer": "w1", "at": NOON,
        "source": "server", "account": "maker/acme", "window": "week", "window_kind": "fixed",
        "length_ms": 7 * 24 * HOUR, "scope": "account", "fraction": 0.0,
        "resets": NOON + 24 * HOUR }),
    );
    let link = fact(
        serde_json::json!({ "provider": "agent-a", "writer": "w1", "at": NOON,
        "account": "maker/acme", "session": "s1", "evidence": "response" }),
    );
    assert!(is_first(Some(reading), false));
    assert!(is_first(Some(link), false));
    assert!(is_first(None, true));
    assert!(!is_first(None, false));
}

/// A stop, as when somebody waits for something else, stores what was read until then. What
/// would be stored batch by batch is, and the rest is read from where that left off.
#[test]
fn what_was_read_when_it_stops_is_stored() {
    let mut machine = Machine::new();
    let wait = TOGETHER / PART_OF_MUCH;
    let source = Ends(
        history(&machine, wait + 3, PART_OF_MUCH),
        Ok(Pass::default()),
    );
    machine.agents[0].sources = vec![Arc::new(source)];
    let stopping = AtomicBool::new(false);
    let work = Work {
        stopping: &stopping,
        ..machine.work()
    };
    let mut batches = 0;
    let fresh = machine.engine().catch_up(&work, &mut |progress| {
        if matches!(progress, Progress::Reading { .. }) {
            batches += 1;
            stopping.store(batches == wait + 2, Ordering::Relaxed);
        }
    });
    assert_eq!(fresh.state, State::Stopped);
    // Not the one it was stopped at.
    assert_eq!(requests(&machine), ((wait + 1) * PART_OF_MUCH) as u64);
    assert_eq!(stopped_at(&machine).as_deref(), Some(&*wait.to_string()));

    let fresh = machine.catch_up();
    assert_eq!(fresh.state, State::CaughtUp);
    assert_eq!(requests(&machine), ((wait + 3) * PART_OF_MUCH) as u64);
    assert_eq!(
        stopped_at(&machine).as_deref(),
        Some(&*(wait + 2).to_string())
    );
}

/// A source that fails may have read much before: that is stored, as it would be batch by
/// batch.
#[test]
fn what_a_source_read_before_it_failed_is_stored() {
    let mut machine = Machine::new();
    let broken = SourceError::Failed {
        what: "reading",
        code: Some(5),
    };
    let source = Ends(history(&machine, 3, PART_OF_MUCH), Err(broken.clone()));
    machine.agents[0].sources = vec![Arc::new(source)];
    let fresh = machine.catch_up();
    assert_eq!(fresh.sources[0].outcome, Err(broken));
    assert_eq!(requests(&machine), 3 * PART_OF_MUCH as u64);
}
