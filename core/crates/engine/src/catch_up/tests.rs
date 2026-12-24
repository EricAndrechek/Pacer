use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use pacer_domain::UtcMs;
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
        Wake::NotYet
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
