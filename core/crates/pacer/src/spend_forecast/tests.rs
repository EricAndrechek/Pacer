#![allow(clippy::unwrap_used)]

use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc::sync_channel;

use pacer_daemon::answers::Answers;
use pacer_daemon::{Keep, LimitsOnline, Midnights};
use pacer_domain::{
    Extras, Fact, ModelId, NanoUsd, ProviderId, Request, RequestId, SessionId, SourceId, Switcher,
    TRANSCRIPT, Tokens, WriterId,
};
use pacer_engine::News;
use pacer_ports::testing::{FlatRules, MemoryStore};
use pacer_ports::{Batch, QUARTERS_OF_A_DAY, Store, StoreError, Views, WriterRole};
use serde_json::{Value, json};

use pacer_forecast::{DayRule, MonthRule};

use super::*;

const MINUTE: i64 = 60_000;
const QUARTER: i64 = 15 * MINUTE;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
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

/// The same, of another session.
fn request_in(session: &str, id: &str, at: i64, dollars: f64) -> Fact {
    let Fact::Request(request) = request(id, at, dollars, "model-a") else {
        unreachable!()
    };
    Fact::Request(Request {
        session: Some(SessionId::new(session)),
        ..request
    })
}

/// Whose `session` is.
fn link(session: &str, account: &str, at: i64) -> Fact {
    let link = json!({ "provider": "agent-a", "writer": "w1", "at": at,
        "account": format!("maker/{account}"), "session": session, "evidence": "response" });
    Fact::Account(serde_json::from_value(link).unwrap())
}

fn stored(facts: Vec<Fact>) -> MemoryStore {
    let store = MemoryStore::with_id(WriterId::new("w1"));
    let mut ledger = store.writer(WriterRole::Daemon).unwrap();
    let batch = Batch {
        facts,
        ..Batch::default()
    };
    ledger.apply(batch, &RULES).unwrap();
    drop(ledger);
    store
}

/// Stores `facts` as the daemon does, and says how: the news of it.
fn write(store: &MemoryStore, facts: Vec<Fact>) -> News {
    let from = store.revision().unwrap();
    let used = facts.iter().filter(|it| matches!(it, Fact::Request(_)));
    let oldest = used.map(Fact::at).min();
    let mut ledger = store.writer(WriterRole::Daemon).unwrap();
    let batch = Batch {
        facts,
        ..Batch::default()
    };
    let changes = ledger.apply(batch, &RULES).unwrap();
    News {
        from,
        to: changes.revision,
        topics: changes.topics.into_iter().collect(),
        oldest,
        moved: changes.reach.moved,
        reread: changes.reach.reread,
        ends: None,
        read: None,
        looked: 0,
    }
}

/// What every day of `store` before `today` makes, worked out anew: of the day, and of the
/// month.
fn anew(store: &MemoryStore, zone: &Zone, today: Day) -> (DayHistory, MonthHistory) {
    let read = |query: &UsageQuery| Ok(store.usage(query)?.value);
    let until = ever_until(zone.slots_of(today).from);
    let read = spent_days_of(&read, zone, until, &Spender::Everybody, Digest::default());
    let days = read.unwrap().0;
    (DayHistory::of(&days), MonthHistory::of(&days, today))
}

/// What `made` has, of the day and of the month.
fn both(made: &Made) -> (DayHistory, MonthHistory) {
    (
        DayHistory::clone(&made.history),
        MonthHistory::clone(&made.month),
    )
}

struct Daemon {
    store: Arc<MemoryStore>,
    keep: Keep,
    sight: Arc<SpendSight>,
    told: Receiver<()>,
}

impl Daemon {
    fn new(facts: Vec<Fact>) -> Self {
        let store = Arc::new(stored(facts));
        let (keep, (tell, told)) = (Keep::default(), sync_channel(10));
        let used = Arc::clone(&store);
        let read = move |query: &UsageQuery| Ok(used.usage(query)?.value);
        let sight = SpendSight::new(
            Box::new(read),
            Box::new(move || _ = tell.try_send(())),
            Box::new(|_| {}),
        );
        let sight = Arc::new(sight.restless());
        keep.forecast_spend_with(Box::new(Arc::clone(&sight)));
        Self {
            store,
            keep,
            sight,
            told,
        }
    }

    fn ask(&self, target: &str) -> Value {
        self.ask_at(target, NOW)
    }

    /// The daemon stores `facts` at `now`, and hears of it.
    fn write(&self, facts: Vec<Fact>, now: i64) {
        let news = write(&self.store, facts);
        self.keep
            .hear(&news, Midnights::of(&Zone::utc(), UtcMs(now)));
    }

    /// What it has of everybody's spend.
    fn model(&self) -> Option<Arc<Model>> {
        let all = lock(&self.sight.shared.kept);
        all.get(&Spender::Everybody)?.model.clone()
    }

    fn ask_at(&self, target: &str, now: i64) -> Value {
        let names = crate::open::window_names();
        let answers = Answers {
            store: self.store.as_ref(),
            names: &names,
            keep: &self.keep,
            zone: &Zone::utc(),
            now: UtcMs(now),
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
        "rule": "past-moments", "typicalMissPercent": 1, "days": 30 });
    // Of the thirty days before, only the first missed: it knew none before it, and said the
    // pace.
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

/// The month's forecast is worked out with the day's, from the same days: thirty days are too
/// few to have a record, so it is not said, but what was spent and the pace are.
#[test]
fn the_month_route_answers_from_the_same_days() {
    let daemon = Daemon::new(mornings());
    let first = daemon.ask("/v1/usage/forecast/month");
    assert_eq!(first["why"], "building", "{first}");
    daemon.told.recv_timeout(WAIT).unwrap();
    let answer = daemon.ask("/v1/usage/forecast/month");
    // Six days of March at $160 and $112 by noon of the 7th: 6.5 days and a minute of 31.
    let pace = 1072.0 * 31.0 / (6.0 + 721.0 / 1440.0);
    let expected = json!({ "schemaVersion": 1, "generatedAt": "2026-03-07T12:00:00Z",
        "revision": answer["revision"], "month": "2026-03", "endsAt": "2026-04-01T00:00:00Z",
        "costUSD": 1072, "paceUSD": (pace * 100.0_f64).round() / 100.0, "why": "firstMonths" });
    assert_eq!(answer, expected);
    // The day's was worked out with it: nobody waits again.
    assert_eq!(daemon.ask("/v1/usage/forecast")["atMidnightUSD"], 160.0);
    assert!(daemon.told.try_recv().is_err());
}

/// Where only days of work cost anything, $160 each, for two hundred days: what is left of March
/// is so many of them, and that is said, with the range of a rule that never missed.
#[test]
fn of_a_month_its_days_of_work_are_said() {
    let mut facts = vec![];
    for ago in 1..=200 {
        let midnight = TODAY - ago * DAY;
        // 2026-03-07 is a Saturday: of the days before it, the sixth and seventh of each week.
        if ago % 7 == 0 || ago % 7 == 6 {
            continue;
        }
        for quarter in 0..16 {
            let at = midnight + 8 * 4 * QUARTER + quarter * QUARTER;
            facts.push(request(&format!("w{ago}-{quarter}"), at, 10.0, "model-a"));
        }
    }
    let daemon = Daemon::new(facts);
    assert_eq!(daemon.ask("/v1/usage/forecast/month")["why"], "building");
    daemon.told.recv_timeout(WAIT).unwrap();
    let answer = daemon.ask("/v1/usage/forecast/month");
    // March 2026 has 22 days of work, of which five were before the 7th: $800 so far, and the
    // pace of 6.5 days and a minute carried on to 31.
    assert_eq!(answer["costUSD"], 800.0, "{answer}");
    let pace = 800.0 * 31.0 / (6.0 + 721.0 / 1440.0);
    assert_eq!(answer["paceUSD"], (pace * 100.0_f64).round() / 100.0);
    assert_eq!(answer["atMonthEndUSD"], 3520.0, "{answer}");
    assert_eq!(
        (&answer["lowUSD"], &answer["highUSD"]),
        (&json!(3520), &json!(3520))
    );
    assert_eq!(answer["rule"], "by-kind-of-day", "{answer}");
    // It missed only on the first days of all, which nothing went before.
    assert!(
        answer["typicalMissPercent"]
            .as_f64()
            .is_some_and(|it| it < 1.0),
        "{answer}"
    );
    assert!(answer.get("why").is_none(), "{answer}");
    // Of an account nobody knows of, the same days, worked out on their own.
    let target = "/v1/usage/forecast/month?account=unattributed";
    assert_eq!(daemon.ask(target)["why"], "building");
    daemon.told.recv_timeout(WAIT).unwrap();
    let nobody = daemon.ask(target);
    assert_eq!(nobody["account"], "unattributed", "{nobody}");
    assert_eq!(nobody["atMonthEndUSD"], 3520.0, "{nobody}");
    // Of one account the point alone: its ranges are not calibrated.
    assert!(nobody.get("lowUSD").is_none(), "{nobody}");
    assert!(nobody.get("highUSD").is_none(), "{nobody}");
}

#[test]
fn a_rule_is_named_in_a_word() {
    assert_eq!(word(DayRule::PastKind.name()), "past-same-kind-of-day");
    assert_eq!(word(DayRule::Pace.name()), "average-pace");
    assert_eq!(word(DayRule::Last.name()), "last-eight-days");
    assert_eq!(word(MonthRule::Weeks.name()), "last-four-weeks");
    assert_eq!(word(MonthRule::Kind.name()), "by-kind-of-day");
}

/// Of what no account is known for: what an account used is not of it, today nor on the days
/// before, and what it says is what those of nobody's alone say.
#[test]
fn of_nobody_what_an_account_used_is_left_out() {
    let mut facts = mornings();
    // Acme's, of another session: $2 a quarter of an hour, all day every day.
    facts.push(link("s2", "acme", TODAY - 40 * DAY));
    for ago in 0..=30 {
        for quarter in 0..96 {
            let at = TODAY - ago * DAY + quarter * QUARTER + 2 * MINUTE;
            if at < NOW {
                facts.push(request_in("s2", &format!("a{ago}-{quarter}"), at, 2.0));
            }
        }
    }
    let daemon = Daemon::new(facts);
    let first = daemon.ask("/v1/usage/forecast?account=unattributed");
    assert_eq!(first["why"], "building", "{first}");
    assert_eq!(first["costUSD"], 112.0, "{first}");
    daemon.told.recv_timeout(WAIT).unwrap();
    let nobody = daemon.ask("/v1/usage/forecast?account=unattributed");
    assert_eq!(nobody["account"], "unattributed", "{nobody}");
    assert_eq!(nobody["costUSD"], 112, "{nobody}");
    assert_eq!(nobody["atMidnightUSD"], 160, "{nobody}");
    assert_eq!(nobody["rule"], "past-moments", "{nobody}");
    // Of everybody, Acme's too.
    assert_eq!(daemon.ask("/v1/usage/forecast")["costUSD"], 208.0);
}

/// A forecaster of everybody's spend in `zone`, of what `facts` used, which writes down the
/// first slot of each read, and cannot read the store while `locked` is above nought.
struct Sight {
    sight: SpendSight,
    store: Arc<MemoryStore>,
    zone: Zone,
    told: Receiver<()>,
    reads: Arc<Mutex<Vec<Slot>>>,
    locked: Arc<AtomicUsize>,
}

impl Sight {
    fn new(facts: Vec<Fact>, zone: Zone) -> Self {
        let store = Arc::new(stored(facts));
        let reads: Arc<Mutex<Vec<Slot>>> = Arc::default();
        let locked = Arc::new(AtomicUsize::new(0));
        let (tell, told) = sync_channel(10);
        let (used, noted, held) = (Arc::clone(&store), Arc::clone(&reads), Arc::clone(&locked));
        let read = move |query: &UsageQuery| {
            if held.load(SeqCst) > 0 {
                return Err(StoreError::Locked);
            }
            if let Some(span) = query.span {
                lock(&noted).push(span.from);
            }
            Ok(used.usage(query)?.value)
        };
        let sight = SpendSight::new(
            Box::new(read),
            Box::new(move || _ = tell.try_send(())),
            Box::new(|_| {}),
        );
        Self {
            sight: sight.restless(),
            store,
            zone,
            told,
            reads,
            locked,
        }
    }

    /// What is said at `now` of everybody's spend, of the days before as they were at `days`.
    fn ask(&self, now: i64, days: DaysFrom) -> SpendOutlook {
        self.ask_in(&self.zone, now, days)
    }

    /// The same, as the daemon asks in `zone`.
    fn ask_in(&self, zone: &Zone, now: i64, days: DaysFrom) -> SpendOutlook {
        let today = zone.day_of(UtcMs(now));
        let read = |query: &UsageQuery| Ok(self.store.usage(query)?.value);
        let mut all = ByAccount::new();
        let span = zone.slots_of(today);
        paged(&read, zone, span, &UsageQuery::default(), &mut |row| {
            take(&mut all, zone, row);
        })
        .unwrap();
        let quarters = together(&all).remove(&today).unwrap_or_default();
        let asked = SpendAsk {
            whose: Spender::Everybody,
            today,
            quarters: quarters.nano.map(NanoUsd),
            unpriced: quarters.unpriced,
        };
        assert_eq!(asked.quarters.len(), QUARTERS_OF_A_DAY);
        self.sight.at_midnight(&asked, days, zone, UtcMs(now))
    }

    /// Stores `facts`, and tells nobody.
    fn write(&self, facts: Vec<Fact>) {
        write(&self.store, facts);
    }

    /// Has it go wrong `here` while `when` is set.
    fn going_wrong(&mut self, here: &'static str, when: &Arc<AtomicUsize>) {
        let when = Arc::clone(when);
        let shared = Arc::get_mut(&mut self.sight.shared).unwrap();
        shared.trial = Box::new(move |there| {
            assert!(
                !(there == here && when.load(SeqCst) > 0),
                "as a test has it"
            );
        });
    }

    fn model(&self) -> Option<Arc<Model>> {
        let all = lock(&self.sight.shared.kept);
        all.get(&Spender::Everybody)?.model.clone()
    }

    /// Until what it has is of the days before `today` at `days`.
    fn wait_for(&self, today: Day, days: DaysFrom) {
        let watch = Stopwatch::start();
        let of =
            |model: &Model| model.now.of.until == today && model.now.of.of == days.before_today;
        while !self.model().is_some_and(|it| of(&it)) {
            assert!(watch.time() < WAIT, "it was never worked out");
            thread::yield_now();
        }
    }

    /// Where each read since the last time began.
    fn read_from(&self) -> Vec<Slot> {
        std::mem::take(&mut *lock(&self.reads))
    }

    /// What every day before `today` makes, worked out anew.
    fn anew(&self, today: Day) -> (DayHistory, MonthHistory) {
        anew(&self.store, &self.zone, today)
    }
}

const BUILDING: SpendOutlook = SpendOutlook::Unsaid(SpendUnsaid::Building);
const FAILED: SpendOutlook = SpendOutlook::Unsaid(SpendUnsaid::Failed);

/// At midnight, with nothing before yesterday changed, what was worked out of the days before
/// is kept and only the day that ended is added: what is made of it is what all of the days
/// make. The days before are read again, to hold against what it was made of. Until it is
/// there the new day is "building".
#[test]
fn at_midnight_only_the_day_that_ended_is_added() {
    let sight = Sight::new(mornings(), Zone::utc());
    let today = Day(TODAY / DAY);
    let days = DaysFrom::all(Revision(1));
    assert_eq!(sight.ask(NOW, days), BUILDING);
    sight.told.recv_timeout(WAIT).unwrap();
    assert!(matches!(sight.ask(NOW, days), SpendOutlook::Said(_)));
    let was = sight.model().unwrap();
    // As the daemon has it then: what was before today is before yesterday.
    let tomorrow = DaysFrom {
        before_today: Revision(2),
        before_yesterday: Revision(1),
    };
    let after = TODAY + DAY + 30 * MINUTE;
    assert_eq!(sight.ask(after, tomorrow), BUILDING);
    sight.told.recv_timeout(WAIT).unwrap();
    let now = sight.model().unwrap();
    assert!(Arc::ptr_eq(&now.before.history, &was.now.history));
    assert!(Arc::ptr_eq(&now.before.month, &was.now.month));
    assert_eq!(both(&now.now), sight.anew(Day(today.0 + 1)));
}

/// The daemon's keep and the forecast together, through its news and a midnight as the daemon
/// has them: news of today after its first hour has nothing worked out again, and at midnight
/// what was worked out is kept and the day that ended added, which is what all of the days
/// make.
#[test]
fn the_keep_and_the_forecast_go_through_a_midnight_together() {
    let daemon = Daemon::new(mornings());
    assert_eq!(daemon.ask("/v1/usage/forecast")["why"], "building");
    daemon.told.recv_timeout(WAIT).unwrap();
    assert_eq!(daemon.ask("/v1/usage/forecast")["atMidnightUSD"], 160.0);
    let was = daemon.model().unwrap();
    daemon.write(
        vec![request("noon", NOW + MINUTE, 1.0, "model-a")],
        NOW + MINUTE,
    );
    let answer = daemon.ask_at("/v1/usage/forecast", NOW + 2 * MINUTE);
    assert_eq!(answer["costUSD"], 113.0, "{answer}");
    assert_ne!(answer["why"], "building", "{answer}");
    assert!(Arc::ptr_eq(
        &daemon.model().unwrap().now.history,
        &was.now.history
    ));
    let after = TODAY + DAY + 30 * MINUTE;
    assert_eq!(
        daemon.ask_at("/v1/usage/forecast", after)["why"],
        "building"
    );
    daemon.told.recv_timeout(WAIT).unwrap();
    let now = daemon.model().unwrap();
    assert!(Arc::ptr_eq(&now.before.history, &was.now.history));
    assert!(Arc::ptr_eq(&now.before.month, &was.now.month));
    let next = Day(TODAY / DAY + 1);
    assert_eq!(both(&now.now), anew(&daemon.store, &Zone::utc(), next));
    // Nobody heard "building" but at midnight: told once.
    assert!(daemon.told.try_recv().is_err());
}

/// Yesterday changed on news, and then two midnights with nothing else changed: each keeps what
/// was worked out, and what is made is what all of the days make.
#[test]
fn a_yesterday_changed_on_news_and_two_midnights_make_what_all_the_days_make() {
    let sight = Sight::new(mornings(), Zone::utc());
    let today = Day(TODAY / DAY);
    let days = DaysFrom::all(Revision(1));
    sight.ask(NOW, days);
    sight.told.recv_timeout(WAIT).unwrap();
    // Of yesterday evening, read late.
    sight.write(vec![request("late", TODAY - HOUR, 5.0, "model-a")]);
    let news = DaysFrom {
        before_today: Revision(2),
        ..days
    };
    sight.ask(NOW, news);
    sight.wait_for(today, news);
    assert_eq!(both(&sight.model().unwrap().now), sight.anew(today));
    let (mut was, mut days) = (sight.model().unwrap(), news);
    for ahead in 1..=2 {
        let next = DaysFrom {
            before_today: Revision(days.before_today.0 + 1),
            before_yesterday: days.before_today,
        };
        let day = Day(today.0 + ahead);
        assert_eq!(sight.ask(TODAY + ahead * DAY + HOUR, next), BUILDING);
        sight.wait_for(day, next);
        let now = sight.model().unwrap();
        assert!(Arc::ptr_eq(&now.before.history, &was.now.history));
        assert!(Arc::ptr_eq(&now.before.month, &was.now.month));
        assert_eq!(both(&now.now), sight.anew(day));
        (was, days) = (now, next);
    }
}

/// A day before yesterday that changed with nobody saying so is found at midnight, when the days
/// before are read again: everything is worked out again.
#[test]
fn an_older_day_changed_unheard_is_found_at_midnight() {
    let sight = Sight::new(mornings(), Zone::utc());
    let today = Day(TODAY / DAY);
    let days = DaysFrom::all(Revision(1));
    sight.ask(NOW, days);
    sight.told.recv_timeout(WAIT).unwrap();
    let was = sight.model().unwrap();
    sight.write(vec![request(
        "unheard",
        TODAY - 5 * DAY + HOUR,
        7.0,
        "model-a",
    )]);
    let tomorrow = DaysFrom {
        before_today: Revision(2),
        before_yesterday: Revision(1),
    };
    let next = Day(today.0 + 1);
    assert_eq!(sight.ask(TODAY + DAY + HOUR, tomorrow), BUILDING);
    sight.wait_for(next, tomorrow);
    let now = sight.model().unwrap();
    assert!(!Arc::ptr_eq(&now.before.history, &was.now.history));
    assert_ne!(*now.before.history, *was.now.history);
    assert_eq!(both(&now.now), sight.anew(next));
}

/// A zone read further ahead, as the daemon reads it two days ahead, is the same zone to the
/// days before: what was worked out answers, and at the midnight before the clocks change and
/// at the one of that day, only the day that ended is added.
#[test]
fn a_change_of_the_clocks_read_ahead_has_nothing_worked_out_again() {
    let sight = Sight::new(mornings(), Zone::utc());
    let today = Day(TODAY / DAY);
    let days = DaysFrom::all(Revision(1));
    sight.ask(NOW, days);
    sight.told.recv_timeout(WAIT).unwrap();
    let said = sight.ask(NOW, days);
    assert!(matches!(said, SpendOutlook::Said(_)), "{said:?}");
    let was = sight.model().unwrap();
    // The clocks go forward at 2:00 the day after tomorrow.
    let ahead = Zone::with_changes(0, [(UtcMs(TODAY + 2 * DAY + 2 * HOUR), 60)]);
    assert_eq!(sight.ask_in(&ahead, NOW, days), said);
    assert!(Arc::ptr_eq(
        &sight.model().unwrap().now.history,
        &was.now.history
    ));
    let (mut was, mut days) = (was, days);
    for after in 1..=2 {
        let next = DaysFrom {
            before_today: Revision(days.before_today.0 + 1),
            before_yesterday: days.before_today,
        };
        assert_eq!(
            sight.ask_in(&ahead, TODAY + after * DAY + HOUR, next),
            BUILDING
        );
        sight.wait_for(Day(today.0 + after), next);
        let now = sight.model().unwrap();
        assert!(Arc::ptr_eq(&now.before.history, &was.now.history));
        assert!(Arc::ptr_eq(&now.before.month, &was.now.month));
        (was, days) = (now, next);
    }
}

/// What goes wrong in saying a forecast of the same day leaves what it was asked to work out
/// queued: that is worked out, and whoever heard "failed" is told.
#[test]
fn a_panic_in_saying_leaves_the_work_queued() {
    let mut sight = Sight::new(mornings(), Zone::utc());
    let wrong = Arc::new(AtomicUsize::new(0));
    sight.going_wrong("spend outlook", &wrong);
    let today = Day(TODAY / DAY);
    let days = DaysFrom::all(Revision(1));
    sight.ask(NOW, days);
    sight.told.recv_timeout(WAIT).unwrap();
    assert!(matches!(sight.ask(NOW, days), SpendOutlook::Said(_)));
    wrong.store(1, SeqCst);
    let news = DaysFrom::all(Revision(2));
    assert_eq!(sight.ask(NOW, news), FAILED);
    sight.wait_for(today, news);
    sight.told.recv_timeout(WAIT).unwrap();
    wrong.store(0, SeqCst);
    assert!(matches!(sight.ask(NOW, news), SpendOutlook::Said(_)));
}

/// What goes wrong in the work, other than a store that cannot be read, tells whoever heard
/// "building", and is "failed" until the days change.
#[test]
fn a_panic_in_the_work_tells_whoever_heard_building() {
    let mut sight = Sight::new(mornings(), Zone::utc());
    let wrong = Arc::new(AtomicUsize::new(1));
    sight.going_wrong("spend forecast", &wrong);
    let days = DaysFrom::all(Revision(1));
    assert_eq!(sight.ask(NOW, days), BUILDING);
    sight.told.recv_timeout(WAIT).unwrap();
    assert_eq!(sight.ask(NOW, days), FAILED);
    wrong.store(0, SeqCst);
    assert!(sight.told.recv_timeout(Duration::from_millis(100)).is_err());
    assert_eq!(sight.ask(NOW, days), FAILED);
    let news = DaysFrom::all(Revision(2));
    assert_eq!(sight.ask(NOW, news), BUILDING);
    sight.told.recv_timeout(WAIT).unwrap();
    assert!(matches!(sight.ask(NOW, news), SpendOutlook::Said(_)));
}

/// News of yesterday has yesterday read again, and only it, and added again only if it
/// changed; meanwhile what was worked out of the same day answers. News of an older day has
/// every day read again.
#[test]
fn news_of_yesterday_reads_only_yesterday_and_the_same_day_answers_meanwhile() {
    let sight = Sight::new(mornings(), Zone::utc());
    let today = Day(TODAY / DAY);
    let days = DaysFrom::all(Revision(1));
    sight.ask(NOW, days);
    sight.told.recv_timeout(WAIT).unwrap();
    let said = sight.ask(NOW, days);
    assert!(matches!(said, SpendOutlook::Said(_)), "{said:?}");
    let was = sight.model().unwrap();
    sight.read_from();
    let news = DaysFrom {
        before_today: Revision(2),
        ..days
    };
    assert_eq!(sight.ask(NOW, news), said);
    sight.wait_for(today, news);
    let from = sight.read_from();
    let yesterday = Zone::utc().slots_of(Day(today.0 - 1)).from;
    assert!(from.iter().all(|it| *it >= yesterday), "{from:?}");
    // Yesterday was as it was: nothing was added again.
    let now = sight.model().unwrap();
    assert!(Arc::ptr_eq(&now.now.history, &was.now.history));
    assert!(Arc::ptr_eq(&now.before.history, &was.before.history));
    assert!(Arc::ptr_eq(&now.now.month, &was.now.month));
    assert!(Arc::ptr_eq(&now.before.month, &was.before.month));
    let older = DaysFrom::all(Revision(3));
    assert_eq!(sight.ask(NOW, older), said);
    sight.wait_for(today, older);
    assert!(sight.read_from().contains(&Slot(i64::MIN)));
    assert_eq!(both(&sight.model().unwrap().now), sight.anew(today));
    // Nobody heard "building" of either: nobody is told.
    assert!(sight.told.try_recv().is_err());
}

/// A store that cannot be read is read again by itself, with nothing changed, and whoever
/// heard "failed" is told once it works. Of the same day, what was worked out answers
/// meanwhile.
#[test]
fn a_store_that_cannot_be_read_is_read_again() {
    let sight = Sight::new(mornings(), Zone::utc());
    let today = Day(TODAY / DAY);
    let days = DaysFrom::all(Revision(1));
    sight.locked.store(1, SeqCst);
    assert_eq!(sight.ask(NOW, days), BUILDING);
    sight.told.recv_timeout(WAIT).unwrap();
    assert_eq!(sight.ask(NOW, days), FAILED);
    sight.locked.store(0, SeqCst);
    sight.told.recv_timeout(WAIT).unwrap();
    let said = sight.ask(NOW, days);
    assert!(matches!(said, SpendOutlook::Said(_)), "{said:?}");
    sight.locked.store(1, SeqCst);
    let news = DaysFrom::all(Revision(2));
    assert_eq!(sight.ask(NOW, news), said);
    // While it goes on failing, nobody who was answered is told anything.
    let failing = sight.told.recv_timeout(Duration::from_millis(100));
    assert!(failing.is_err());
    assert_eq!(sight.ask(NOW, news), said);
    sight.locked.store(0, SeqCst);
    sight.wait_for(today, news);
    assert_eq!(sight.ask(NOW, news), said);
}

/// The rest after the work of one day does not keep the next waiting: a build just before
/// midnight would else hold up the one after it for nine times as long.
#[test]
fn a_new_day_is_not_kept_waiting_by_the_rest_after_the_one_before() {
    let mut sight = Sight::new(mornings(), Zone::utc());
    // So that the rest after a build of half a millisecond is fifty seconds.
    Arc::get_mut(&mut sight.sight.shared).unwrap().resting = 100_000;
    let days = DaysFrom::all(Revision(1));
    assert_eq!(sight.ask(NOW, days), BUILDING);
    sight.told.recv_timeout(WAIT).unwrap();
    let tomorrow = DaysFrom {
        before_today: Revision(2),
        before_yesterday: Revision(1),
    };
    let after = TODAY + DAY + MINUTE;
    assert_eq!(sight.ask(after, tomorrow), BUILDING);
    sight.told.recv_timeout(Duration::from_secs(5)).unwrap();
}

/// Of a zone whose clocks change: a day of 23 hours and one of 25 are each read whole, an hour
/// that the clocks go through twice in the quarters of the clock with both, and a forecast is
/// worked out of them and asked.
#[test]
fn days_of_23_and_25_hours_are_read_whole() {
    // At -5:00, and -4:00 from 2026-03-08 7:00 UTC to 2026-11-01 6:00 UTC.
    let (spring, autumn) = (1_772_953_200_000, 1_793_512_800_000);
    let zone = Zone::with_changes(-300, [(UtcMs(spring), -240), (UtcMs(autumn), -300)]);
    let mut facts = vec![];
    // $1 at a minute past each quarter of an hour, from the midnight before each change to the
    // one after the next day.
    for change in [spring, autumn] {
        let first = zone
            .slots_of(Day(zone.day_of(UtcMs(change)).0 - 1))
            .from
            .start()
            .0;
        let last = zone
            .slots_of(Day(zone.day_of(UtcMs(change)).0 + 1))
            .from
            .start()
            .0;
        let mut at = first + MINUTE;
        while at < last {
            facts.push(request(&format!("q{at}"), at, 1.0, "model-a"));
            at += QUARTER;
        }
    }
    let sight = Sight::new(facts, zone.clone());
    let read = |query: &UsageQuery| Ok(sight.store.usage(query)?.value);
    let until = ever_until(zone.slots_of(Day(zone.day_of(UtcMs(autumn)).0 + 2)).from);
    let (days, _) =
        spent_days_of(&read, &zone, until, &Spender::Everybody, Digest::default()).unwrap();
    let totals: Vec<f64> = days.iter().map(SpentDay::total).collect();
    assert_eq!(totals, [96.0, 92.0, 96.0, 100.0]);
    // From 2:00 to 3:00 there was no time; from 1:00 to 2:00 there was twice as much.
    let hour = |day: &SpentDay, from: f64| day.by((from + 1.0) / 24.0) - day.by(from / 24.0);
    assert_eq!((hour(&days[1], 2.0), hour(&days[1], 3.0)), (0.0, 4.0));
    assert_eq!((hour(&days[3], 1.0), hour(&days[3], 2.0)), (8.0, 4.0));
    // At 1:30 the second time, on the day of 25 hours.
    let now = autumn + 30 * MINUTE;
    assert_eq!(zone.minute_of_day(UtcMs(now)), 90);
    let days = DaysFrom::all(Revision(1));
    assert_eq!(sight.ask(now, days), BUILDING);
    sight.told.recv_timeout(WAIT).unwrap();
    let first = SpendOutlook::Unsaid(SpendUnsaid::FirstDays);
    assert_eq!(sight.ask(now, days), first);
    let today = zone.day_of(UtcMs(now));
    assert_eq!(both(&sight.model().unwrap().now), sight.anew(today));
}

/// What a night costs, of eight accounts of two years in a store on disk: the work on each
/// when it is first asked about, at midnight (the days before yesterday read again and held
/// against what they were, and yesterday added), and on news of yesterday. Run by hand on a quiet
/// computer: `cargo test -p pacer --bin pacer what_a_night_costs -- --ignored --nocapture`.
#[test]
#[ignore = "it measures, and writes a store of two years first"]
fn what_a_night_costs() {
    use pacer_domain::AccountId;
    use pacer_store_sqlite::SqliteStore;

    const ACCOUNTS: i64 = 8;
    const DAYS: i64 = 730;
    let folder = std::env::temp_dir().join(format!("pacer-night-{}", std::process::id()));
    let store = SqliteStore::open(&folder).unwrap();
    let mut facts: Vec<Fact> = (0..ACCOUNTS)
        .map(|it| {
            link(
                &format!("s{it}"),
                &format!("a{it}"),
                TODAY - (DAYS + 9) * DAY,
            )
        })
        .collect();
    let mut dice = 7_u64;
    let mut throw = || {
        dice = dice.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (dice >> 11) as f64 / (1_u64 << 53) as f64
    };
    // From 8:00 to 18:00, a request a quarter of an hour of each account; on a weekend, some.
    for ago in 0..DAYS {
        let midnight = TODAY - ago * DAY;
        let weekend = (midnight / DAY + 3).rem_euclid(7) >= 5;
        for account in 0..ACCOUNTS {
            for quarter in 32..72 {
                let dollars = 0.1 + 2.0 * throw();
                if weekend && throw() < 0.7 {
                    continue;
                }
                let id = format!("{account}-{ago}-{quarter}");
                let at = midnight + quarter * QUARTER + MINUTE;
                facts.push(request_in(&format!("s{account}"), &id, at, dollars));
            }
        }
    }
    let requests = facts.len() - 8;
    for chunk in facts.chunks(20_000) {
        let mut ledger = store.writer(WriterRole::Daemon).unwrap();
        let batch = Batch {
            facts: chunk.to_vec(),
            ..Batch::default()
        };
        ledger.apply(batch, &RULES).unwrap();
    }
    let store = Arc::new(store);
    let used = Arc::clone(&store);
    let shared = Shared {
        read: Box::new(move |query| Ok(used.usage(query)?.value)),
        trial: Box::new(|_| {}),
        told: Box::new(|| {}),
        say: Box::new(|_| {}),
        kept: Mutex::default(),
        resting: 0,
        read_again: READ_AGAIN,
    };
    let (today, zone) = (Day(TODAY / DAY), Zone::utc());
    let [mut anew, mut midnight, mut same, mut changed] = [Duration::ZERO; 4];
    // Of the work anew, what the day's history and the month's take of the days read.
    let [mut of_days, mut of_months] = [Duration::ZERO; 2];
    for account in 0..ACCOUNTS {
        let whose = Spender::Account(AccountId::new(format!("maker/a{account}")));
        let job = |today: Day, days: DaysFrom| Job {
            whose: whose.clone(),
            key: Key {
                today,
                zone: zone.clone(),
                days,
            },
        };
        let timed = |job: &Job, start: Option<Start>, sum: &mut Duration| {
            let watch = Stopwatch::start();
            let model = make(&shared, job, start).unwrap();
            *sum += watch.time();
            model
        };
        let first = job(today, DaysFrom::all(Revision(1)));
        let model = timed(&first, None, &mut anew);
        let until = ever_until(zone.slots_of(Day(today.0 - 1)).from);
        let (days, _) =
            spent_days_of(&*shared.read, &zone, until, &whose, Digest::default()).unwrap();
        let watch = Stopwatch::start();
        drop(DayHistory::of(&days));
        of_days += watch.time();
        let watch = Stopwatch::start();
        drop(MonthHistory::of(&days, Day(today.0 - 1)));
        of_months += watch.time();
        let next = DaysFrom {
            before_today: Revision(2),
            before_yesterday: Revision(1),
        };
        let next = job(Day(today.0 + 1), next);
        let start = Start::of(&model, &next.key.before());
        assert!(start.as_ref().is_some_and(|it| it.check));
        let model = timed(&next, start, &mut midnight);
        let news = DaysFrom {
            before_today: Revision(3),
            before_yesterday: Revision(1),
        };
        let news = job(Day(today.0 + 1), news);
        let start = Start::of(&model, &news.key.before());
        assert!(start.as_ref().is_some_and(|it| it.with.is_some()));
        timed(&news, start, &mut same);
        let start = Start::of(&model, &news.key.before()).map(|it| Start { with: None, ..it });
        timed(&news, start, &mut changed);
    }
    drop(shared);
    drop(store);
    std::fs::remove_dir_all(&folder).unwrap();
    let each = |sum: Duration| sum / u32::try_from(ACCOUNTS).unwrap();
    println!(
        "{ACCOUNTS} accounts of {DAYS} days, {requests} requests. Each: anew {:?}, at midnight \
         {:?}, on news of a yesterday that did not change {:?}, and of one that did {:?}. Of \
         the days read, the day's history takes {:?}, the month's {:?}.",
        each(anew),
        each(midnight),
        each(same),
        each(changed),
        each(of_days),
        each(of_months)
    );
    // From 0:00 to 1:00, asked of each once a second, every ask with news of the first hour.
    // Before, each was worked out anew, at most a tenth of the time: of eight, eight tenths of
    // the hour. Now midnight reads the days before again once, and each ask after it reads
    // yesterday, and adds it again only where it changed.
    let resting = f64::from(RESTING + 1);
    let before = 3600.0 * (ACCOUNTS as f64 / resting).min(1.0);
    let now = midnight.as_secs_f64() + 3600.0 * ACCOUNTS as f64 * each(same).as_secs_f64();
    println!(
        "From midnight to one, asked of each once a second: {before:.0} s of work before, \
         {now:.1} s now; at midnight {:.1} s of \"building\" before, {:.2} s now.",
        anew.as_secs_f64(),
        midnight.as_secs_f64()
    );
}
