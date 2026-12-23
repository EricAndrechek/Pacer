#![allow(clippy::unwrap_used)]

use std::sync::mpsc::sync_channel;

use pacer_daemon::answers::Answers;
use pacer_daemon::{Keep, LimitsOnline};
use pacer_domain::{
    Extras, Fact, ModelId, ProviderId, Request, RequestId, SessionId, SourceId, Switcher,
    TRANSCRIPT, Tokens, WriterId,
};
use pacer_ports::testing::{FlatRules, MemoryStore};
use pacer_ports::{Batch, Store, Views, WriterRole};
use serde_json::{Value, json};

use super::*;

const MINUTE: i64 = 60_000;
const QUARTER: i64 = 15 * MINUTE;
const DAY: i64 = 24 * 60 * MINUTE;
/// 2026-03-07, a Saturday, at midnight UTC.
const TODAY: i64 = 1_772_841_600_000;
/// Its noon.
const NOW: i64 = TODAY + DAY / 2;
const WAIT: Duration = Duration::from_secs(120);
/// So that a token costs a nano-dollar, and a million of them a tenth of a cent.
const RULES: FlatRules = FlatRules {
    nano_per_token: 1,
    nano_per_token_b: 1,
    by_remote: true,
};

/// Of so many dollars, at `at`.
fn request(id: &str, at: i64, dollars: f64, model: &str) -> Fact {
    #[allow(clippy::cast_possible_truncation)]
    let tokens = (dollars * 1e9).round() as u64;
    Fact::Request(Request {
        provider: ProviderId::new("agent-a"),
        writer: WriterId::new("w1"),
        other_writers: vec![],
        source: SourceId::new(TRANSCRIPT),
        reader: 1,
        at: UtcMs(at),
        id: RequestId::new(id, None),
        session: Some(SessionId::new("s1")),
        other_sessions: vec![],
        turn: None,
        model: Some(ModelId::new(model)),
        folder: None,
        other_folders: vec![],
        login: None,
        client: None,
        finished: true,
        tokens: Tokens {
            output: Some(tokens),
            ..Tokens::default()
        },
        speed: None,
        region: None,
        cost: None,
        extras: Extras::default(),
    })
}

/// Thirty days that each cost $3 a quarter of an hour until 8:00 and $1 after, $160, and today
/// as far as noon: by then the pace says $224, and what came after noon on the days before
/// $160.
fn mornings() -> Vec<Fact> {
    let mut facts = vec![];
    for ago in 0..=30 {
        let midnight = TODAY - ago * DAY;
        for quarter in 0..96 {
            let at = midnight + quarter * QUARTER + MINUTE;
            if at >= NOW {
                break;
            }
            let dollars = if quarter < 32 { 3.0 } else { 1.0 };
            facts.push(request(
                &format!("r{ago}-{quarter}"),
                at,
                dollars,
                "model-a",
            ));
        }
    }
    facts
}

struct Daemon {
    store: Arc<MemoryStore>,
    keep: Keep,
    told: Receiver<()>,
}

impl Daemon {
    fn new(facts: Vec<Fact>) -> Self {
        let store = MemoryStore::with_id(WriterId::new("w1"));
        let mut ledger = store.writer(WriterRole::Daemon).unwrap();
        let batch = Batch {
            facts,
            ..Batch::default()
        };
        ledger.apply(batch, &RULES).unwrap();
        drop(ledger);
        let store = Arc::new(store);
        let (keep, (tell, told)) = (Keep::default(), sync_channel(10));
        let used = Arc::clone(&store);
        let read = move |query: &UsageQuery| Ok(used.usage(query)?.value);
        let sight = SpendSight::new(
            Box::new(read),
            Box::new(move || _ = tell.try_send(())),
            Box::new(|_| {}),
        );
        keep.forecast_spend_with(Box::new(sight.restless()));
        Self { store, keep, told }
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
}

/// What the daemon answers with the forecast that `pacer daemon` has, from a store: building,
/// and then, once whoever asked was told, what came after noon on the days before.
#[test]
fn the_route_answers_from_the_days_of_a_store() {
    let daemon = Daemon::new(mornings());
    let first = daemon.ask("/v1/usage/forecast");
    assert_eq!(first["why"], "building", "{first}");
    assert_eq!(first["costUSD"], 112.0, "{first}");
    daemon.told.recv_timeout(WAIT).unwrap();
    let answer = daemon.ask("/v1/usage/forecast");
    let expected = json!({ "schemaVersion": 1, "generatedAt": "2026-03-07T12:00:00Z",
        "revision": answer["revision"], "date": "2026-03-07", "endsAt": "2026-03-08T00:00:00Z",
        "costUSD": 112, "atMidnightUSD": 160, "lowUSD": 160, "highUSD": 160,
        "rule": "past-moments" });
    assert_eq!(answer, expected);
    // Nobody is told twice.
    assert!(daemon.told.try_recv().is_err());
    // Nothing was used by an account that nobody knows of.
    let nobody = daemon.ask("/v1/usage/forecast?account=unattributed");
    assert_eq!(nobody["costUSD"], 112.0, "{nobody}");
}

/// A request of today with no known price: today cost more than anyone can say.
#[test]
fn of_a_today_with_a_request_of_no_price_nothing_is_said() {
    let mut facts = mornings();
    facts.push(request("free?", NOW - MINUTE, 1.0, FlatRules::UNPRICED));
    let daemon = Daemon::new(facts);
    let answer = daemon.ask("/v1/usage/forecast");
    assert_eq!(answer["why"], "unpriced", "{answer}");
    assert_eq!(answer["unpriced"], 1, "{answer}");
    assert_eq!(answer["costUSD"], 112.0, "{answer}");
    assert!(answer.get("atMidnightUSD").is_none());
    // Nothing was worked out for it: nobody is told of anything.
    assert!(
        daemon
            .told
            .recv_timeout(Duration::from_millis(200))
            .is_err()
    );
}

#[test]
fn a_rule_is_named_in_a_word() {
    assert_eq!(word(DayRule::PastKind), "past-same-kind-of-day");
    assert_eq!(word(DayRule::Pace), "average-pace");
    assert_eq!(word(DayRule::Last), "last-eight-days");
}
