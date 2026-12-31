use pacer_domain::gate::{Counts, Model};
use pacer_domain::{
    AccountLink, Amount, Evidence, Extras, Fact, LimitReading, LimitScope, SourceId, WindowId,
    WindowKind,
};
use pacer_ports::{Batch, Store, WriterRole};

use super::*;
use crate::testing::{HOUR, Machine, NOON, agent, request};

mod at_work;
mod late;
mod logins;
mod numbered;
mod refused;
mod resumed;

const MINUTE: i64 = 60_000;

struct World(Machine);

/// A reading of the window `day`. Days are short here.
fn day(ago: i64, percent: f64, session: &str) -> LimitReading {
    LimitReading {
        provider: agent(),
        writer: WriterId::new("w"),
        other_writers: vec![],
        at: UtcMs(NOON - ago * MINUTE),
        undated: false,
        source: SourceId::new("statusline"),
        account: None,
        linked: false,
        session: Some(SessionId::new(session)),
        unheard: false,
        login: None,
        window: WindowId::new("day"),
        label: Some("d".into()),
        kind: WindowKind::Rolling,
        length_ms: Some(5 * HOUR),
        scope: LimitScope::Account,
        scope_of: None,
        scope_is_number: false,
        amount: Amount::share(percent / 100.0),
        step: Some(0.01),
        low_by: Some(0.01),
        starts: None,
        resets: Some(UtcMs(NOON + 2 * HOUR)),
        at_end: vec![],
        refusing: None,
        binding: None,
        severity: None,
        extras: Extras::default(),
    }
}

fn week(ago: i64, percent: f64, session: &str) -> LimitReading {
    LimitReading {
        window: WindowId::new("week"),
        label: Some("w".into()),
        length_ms: Some(7 * 24 * HOUR),
        resets: Some(UtcMs(NOON + 50 * HOUR)),
        ..day(ago, percent, session)
    }
}

fn of(account: &str, reading: LimitReading) -> LimitReading {
    LimitReading {
        account: Some(AccountId::in_realm("acme.com", account)),
        source: SourceId::new("plugin"),
        refusing: Some(false),
        ..reading
    }
}

fn link(ago: i64, account: &str, session: Option<&str>) -> Fact {
    moved(ago, account, session, Evidence::Response)
}

fn moved(ago: i64, account: &str, session: Option<&str>, evidence: Evidence) -> Fact {
    AccountLink {
        provider: agent(),
        writer: WriterId::new("w"),
        at: UtcMs(NOON - ago * MINUTE),
        account: (!account.is_empty()).then(|| AccountId::in_realm("acme.com", account)),
        session: session.map(SessionId::new),
        login: None,
        evidence,
        plan: None,
        name: None,
        extras: Extras::default(),
    }
    .into()
}

impl World {
    fn new(facts: impl IntoIterator<Item = Fact>) -> Self {
        let world = Self(Machine::new());
        world.learn(facts);
        world
    }

    fn learn(&self, facts: impl IntoIterator<Item = Fact>) {
        let store = &self.0.store;
        let facts = facts.into_iter().map(|mut fact| {
            match &mut fact {
                Fact::Limit(one) => one.writer = store.id().clone(),
                Fact::Account(one) => one.writer = store.id().clone(),
                Fact::Request(one) => one.writer = store.id().clone(),
                _ => {}
            }
            fact
        });
        let batch = Batch {
            facts: facts.collect(),
            ..Batch::default()
        };
        let mut ledger = store.writer(WriterRole::Command).unwrap();
        ledger.apply(batch, &self.0.rules).unwrap();
    }

    fn ask<T>(&self, question: impl Fn(Asked) -> StoreResult<T>) -> T {
        let store = &self.0.store;
        let owners = Owners::read(store, &[], &agent(), UtcMs(NOON)).unwrap();
        // Whoever asks only which login the machine is on reads nothing of the limits, and
        // hears the same, whatever this test is about.
        let links = store.account_links().unwrap().value;
        let logins = Owners::of_logins(&links, &[], &agent(), UtcMs(NOON));
        let here = store.id();
        assert_eq!(logins.default_login(here), owners.default_login(here));
        question(Asked {
            views: store,
            agent: &agent(),
            here,
            now: UtcMs(NOON),
            switched_to: None,
            owners: &owners,
            began: None,
            has_own: false,
        })
        .unwrap()
    }

    fn limits(&self) -> Limits {
        let limits = self.ask(|asked| asked.limits());
        // Whoever shows them has the same, whatever this test is about.
        let mut shown = self.shown();
        shown.sort_by_key(|window| limits.windows.iter().position(|judged| judged == window));
        assert_eq!(shown, limits.windows);
        limits
    }

    fn shown(&self) -> Vec<Window> {
        let shown = limits_now(&self.0.store, UtcMs(NOON)).unwrap().into_iter();
        shown
            .map(
                |LimitNow {
                     reading, window, ..
                 }| {
                    let percent = reading.amount.used_fraction().unwrap() * 100.0;
                    assert!((percent - window.percent).abs() < 1e-9);
                    assert_eq!(
                        (reading.identity(), reading.name()),
                        (window.id.clone(), window.label.clone())
                    );
                    window
                },
            )
            .collect()
    }

    /// `account label percent`, in the order they are told.
    fn levels(&self) -> Vec<String> {
        let windows = self.limits().windows.into_iter();
        windows
            .map(|w| format!("{} {} {}", w.account, w.label, w.percent))
            .collect()
    }

    fn session(&self, id: &str) -> Session {
        self.ask(|asked| asked.session(id)).unwrap_or_default()
    }
}

/// With a part of a second to go a request would still be refused.
#[test]
fn a_window_is_not_over_a_moment_early() {
    let in_ms = |ms: i64| LimitReading {
        resets: Some(UtcMs(NOON + ms)),
        ..day(5, 100.0, "s1")
    };
    let left = [400, 1_000, 0, -400].map(|ms| {
        let window = World::new([in_ms(ms).into()]).limits().windows.remove(0);
        (window.resets_in, window.is_due())
    });
    let expected = [(1, false), (1, false), (0, true), (0, true)];
    assert_eq!(left, expected.map(|(seconds, due)| (Some(seconds), due)));
}

#[test]
fn one_login_without_a_name_is_still_a_login() {
    let world = World::new([
        day(20, 40.0, "s1").into(),
        day(10, 45.0, "s1").into(),
        day(0, 50.0, "s1").into(),
        week(0, 12.0, "s1").into(),
    ]);
    assert_eq!(world.levels(), [" d 50", " w 12"]);
    let limits = world.limits();
    assert_eq!(
        limits.logins,
        [Login {
            account: String::new(),
            plan: String::new(),
            active: true,
            sessions: 1
        }]
    );
    let day = &limits.windows[0];
    assert_eq!(day.id, "day");
    assert_eq!(day.resets_in, Some(2 * 3600));
    assert_eq!((day.half_hour, day.ten_minutes), (Some(30.0), Some(30.0)));
    assert_eq!((day.read_ago, day.read_every), (Some(0), 300));
    // 30 points an hour for five minutes, and the point it may be low by.
    assert_eq!(day.safe_limit(), 96);
    assert_eq!(world.session("s1").account.as_deref(), Some(""));
    assert_eq!(world.ask(|asked| asked.session("s2")), None);
}

#[test]
fn a_session_finds_its_login_by_when_the_windows_reset() {
    let later = |reading: LimitReading| LimitReading {
        resets: reading.resets.map(|at| UtcMs(at.0 + HOUR)),
        ..reading
    };
    let world = World::new([
        of("acme", day(9, 60.0, "s1")).into(),
        of("acme", week(9, 20.0, "s1")).into(),
        of("globex", later(day(8, 5.0, "s2"))).into(),
        of("globex", later(week(8, 5.0, "s2"))).into(),
        // Whoever this is, all it has resets when Acme's does.
        day(1, 64.0, "s3").into(),
        week(1, 20.0, "s3").into(),
    ]);
    assert_eq!(
        world.levels(),
        ["acme d 64", "acme w 20", "globex d 5", "globex w 5"]
    );
    assert_eq!(world.session("s3").account.as_deref(), Some("acme"));
    let sessions: Vec<_> = world.limits().logins.iter().map(|l| l.sessions).collect();
    assert_eq!(sessions, [2, 1]);

    // One window that does not fit is another login.
    world.learn([day(1, 64.0, "s4").into(), later(week(1, 70.0, "s4")).into()]);
    assert_eq!(world.session("s4").account.as_deref(), Some(""));
    assert_eq!(world.levels()[..2], [" d 64", " w 70"]);
}

#[test]
fn a_change_of_the_machines_login_leaves_its_sessions_in_doubt() {
    let world = World::new([
        of("acme", day(40, 60.0, "s1")).into(),
        of("globex", day(2, 5.0, "s2")).into(),
        link(300, "acme", None),
        link(240, "acme", Some("s1")),
        link(60, "globex", Some("own")),
    ]);
    let s1 = world.session("s1");
    assert_eq!(s1.account.as_deref(), Some("acme"));
    assert_eq!(s1.since, Some(UtcMs(NOON - 300 * MINUTE)));
    assert_eq!(s1.may_still_bill, [""; 0]);
    assert!(world.limits().logins[0].active);
    assert_eq!(world.limits().logins[0].account, "acme");

    world.learn([link(30, "globex", None), link(20, "globex", None)]);
    let login = world.ask(|asked| Ok(asked.default_login())).unwrap();
    assert_eq!(login.account, "globex");
    assert_eq!(login.changed, UtcMs(NOON - 30 * MINUTE));
    let s1 = world.session("s1");
    assert_eq!(s1.account.as_deref(), Some("globex"));
    assert_eq!(s1.may_still_bill, ["acme"]);

    // Its next answer clears that up.
    world.learn([link(1, "acme", Some("s1"))]);
    let s1 = world.session("s1");
    assert_eq!((s1.account.as_deref(), s1.since), (Some("acme"), None));
    // One with a login of its own was never moved.
    world.learn([link(400, "initech", Some("ci"))]);
    let ci = world.session("ci");
    assert_eq!((ci.account.as_deref(), ci.since), (Some("initech"), None));
}

#[test]
fn of_two_sessions_in_one_second_the_higher_level_counts() {
    for order in [["a", "b"], ["b", "a"]] {
        let [higher, lower] = order;
        let told = [
            day(1, 40.0, lower),
            day(1, 99.0, higher),
            week(1, 20.0, lower),
            week(1, 20.0, higher),
        ];
        assert_eq!(
            World::new(told.map(Fact::from)).levels(),
            [" d 99", " w 20"]
        );
    }
}

/// 2026-12-24: half of a week was given back. A poll said so two minutes ago, and the sessions
/// that answer since say what was asked before it, and then the same as the poll.
#[test]
fn a_limit_given_back_is_told_as_soon_as_a_poll_says_so() {
    let polled = |ago, percent| LimitReading {
        source: SourceId::new("usage-endpoint"),
        session: None,
        low_by: None,
        ..of("one", week(ago, percent, ""))
    };
    let heard = |ago, percent| of("one", week(ago, percent, "s1"));
    let shown = |told: &[LimitReading]| {
        let world = World::new(told.iter().cloned().map(Fact::from));
        world.levels()
    };
    let week = |percent: f64| [format!("one w {percent}")];
    assert_eq!(shown(&[polled(5, 97.0), heard(3, 98.0)]), week(98.0));
    assert_eq!(
        shown(&[polled(5, 97.0), heard(3, 98.0), polled(2, 50.0)]),
        week(50.0)
    );
    let after = [
        polled(5, 97.0),
        heard(3, 98.0),
        polled(2, 50.0),
        heard(1, 50.0),
    ];
    assert_eq!(shown(&after), week(50.0));
    // A session's answer to a request from before the poll says the level of then.
    let late = [polled(5, 97.0), polled(2, 50.0), heard(1, 98.0)];
    assert_eq!(shown(&late), week(50.0));
    // Without the poll, a session's lower answer may be one that took long, for ten minutes.
    assert_eq!(
        shown(&[polled(5, 97.0), heard(3, 98.0), heard(1, 50.0)]),
        week(98.0)
    );
    // Nor is it one where its session is not named: what came with an answer is never a poll.
    let unnamed = |ago, percent| LimitReading {
        session: None,
        ..heard(ago, percent)
    };
    assert_eq!(
        shown(&[polled(5, 97.0), unnamed(3, 98.0), unnamed(1, 50.0)]),
        week(98.0)
    );
}

/// Believed in parts, each from where the one before stopped, the readings of a limit give
/// what all of them at once do: whoever said them, polls or sessions, a point or two apart,
/// late, with no date or no time of reset, of the window before or the next; over more than
/// twenty minutes, so that the levels long before and the last fall that was asked for count;
/// and over more than two windows, so that what each said of one long over is left out.
#[test]
fn a_limit_believed_on_from_before_is_believed_as_all_at_once() {
    // A small generator of its own: the same cases every time.
    let mut seed: u64 = 0x5eed_1e55;
    let mut next = |below: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % below
    };
    for case in 0..800 {
        // Of the week over some hours, or of the (short) day over several of its windows.
        let is_day = case % 2 == 1;
        let (length, most) = if is_day {
            (5 * HOUR, 50)
        } else {
            (7 * 24 * HOUR, 4)
        };
        let count = 1 + next(60);
        let mut ago = 120 + i64::try_from(most * 30).unwrap();
        let mut readings = vec![];
        for _ in 0..count {
            ago -= i64::try_from(next(most)).unwrap();
            let percent = 40.0 + next(60) as f64;
            let session = ["s1", "s2", "s3"][usize::try_from(next(3)).unwrap()];
            let window = if is_day { day } else { week };
            let mut reading = of("one", window(ago, percent, session));
            // The window open then: one resets every `length` from the time the first does.
            let first = reading.resets.unwrap().0;
            let open = first + ((reading.at.0 - first).div_euclid(length) + 1) * length;
            reading.resets = Some(UtcMs(open));
            match next(8) {
                0 | 1 => {
                    reading.source = SourceId::new("usage-endpoint");
                    (reading.session, reading.low_by) = (None, None);
                }
                2 => reading.undated = true,
                3 => reading.resets = Some(UtcMs(open + length)),
                4 => reading.resets = Some(UtcMs(open - length)),
                5 => reading.resets = None,
                6 => (reading.undated, reading.resets) = (true, None),
                _ => {}
            }
            readings.push(reading);
        }
        let all: Vec<&LimitReading> = readings.iter().collect();
        let whole = levels_after(&mut Believed::default(), &all);
        let (mut belief, mut parts, mut from) = (Believed::default(), vec![], 0);
        let mut cuts: Vec<usize> = (0..next(4)).map(|_| next(count + 1) as usize).collect();
        cuts.push(all.len());
        cuts.sort_unstable();
        for cut in cuts {
            for heard in heard_after(&mut belief, &all[from..cut]) {
                heard.onto(&mut parts);
            }
            from = cut;
        }
        assert_eq!(parts, whole, "{readings:#?}");
    }
}

#[test]
fn a_switcher_takes_the_sessions_along() {
    let world = World::new([
        of("acme", day(40, 60.0, "s1")).into(),
        link(300, "acme", None),
        link(240, "acme", Some("s1")),
        moved(10, "globex", None, Evidence::Switcher),
    ]);
    let s1 = world.session("s1");
    assert_eq!(s1.account.as_deref(), Some("globex"));
    assert_eq!(s1.may_still_bill, [""; 0]);
}

#[test]
fn a_refusal_stands_until_the_window_resets_or_a_request_goes_through() {
    let refusal = |ago, percent: Option<f64>| {
        let mut refusal = of("acme", day(ago, 0.0, "s1"));
        refusal.amount.fraction = percent.map(|percent| percent / 100.0);
        refusal.refusing = Some(true);
        refusal
    };
    let first = |world: &World| world.limits().windows.remove(0);

    let world = World::new([refusal(30, None).into()]);
    assert_eq!(
        (first(&world).percent, first(&world).refusing),
        (100.0, true)
    );

    // A statusline has no word on it, so it stands.
    world.learn([link(60, "acme", Some("s1")), day(5, 71.0, "s1").into()]);
    assert_eq!(
        (first(&world).percent, first(&world).refusing),
        (71.0, true)
    );
    world.learn([of("acme", day(2, 72.0, "s1")).into()]);
    assert_eq!(
        (first(&world).percent, first(&world).refusing),
        (72.0, false)
    );

    // With no word on when it ends, somebody has to try.
    let undated = |ago| LimitReading {
        resets: None,
        ..refusal(ago, Some(50.0))
    };
    assert!(first(&World::new([undated(10).into()])).refusing);
    assert!(!first(&World::new([undated(20).into()])).refusing);
}

#[test]
fn what_is_long_over_says_nothing() {
    let over = |hours: i64| LimitReading {
        resets: Some(UtcMs(NOON - hours * HOUR)),
        ..of("acme", day(hours * 60 + 10, 97.0, "s1"))
    };
    let world = World::new([over(1).into(), of("acme", week(90, 30.0, "s1")).into()]);
    let limits = world.limits();
    assert!(limits.windows[0].is_due());
    assert_eq!(limits.windows[0].resets_in, Some(-3600));
    let world = World::new([over(6).into(), of("acme", week(90, 30.0, "s1")).into()]);
    assert_eq!(world.levels(), ["acme w 30"]);
}

#[test]
fn a_window_that_ended_and_is_not_named_any_more_is_gone() {
    let short = |ago| LimitReading {
        resets: Some(UtcMs(NOON - HOUR)),
        ..of("acme", day(ago, 90.0, "s1"))
    };
    let levels = |long: LimitReading| World::new([short(70).into(), long.into()]).levels();
    // Nothing was said since: nobody knows that it is gone.
    let before = of("acme", week(65, 10.0, "s1"));
    assert_eq!(levels(before), ["acme d 90", "acme w 10"]);
    let since = of("acme", week(5, 10.0, "s1"));
    assert_eq!(levels(since), ["acme w 10"]);
    // Others may know less, and other logins have other limits.
    let statusline = LimitReading {
        source: SourceId::new("statusline"),
        ..of("acme", week(5, 10.0, "s1"))
    };
    assert_eq!(levels(statusline), ["acme d 90", "acme w 10"]);
    let globex = of("globex", week(5, 10.0, "s2"));
    assert_eq!(levels(globex), ["acme d 90", "globex w 10"]);
    // One that never ends is not over because it did not move.
    let balance = LimitReading {
        kind: WindowKind::None,
        length_ms: None,
        resets: None,
        ..short(70)
    };
    let since = of("acme", week(5, 10.0, "s1"));
    let world = World::new([balance.into(), since.into()]);
    assert_eq!(world.levels(), ["acme d 90", "acme w 10"]);
}

#[test]
fn what_is_not_stored_yet_counts_as_if_it_were() {
    let stored: [Fact; 4] = [
        of("acme", day(20, 40.0, "s1")).into(),
        of("acme", week(20, 10.0, "s1")).into(),
        of("acme", day(10, 45.0, "s1")).into(),
        link(300, "acme", None),
    ];
    let told: [Fact; 4] = [
        of("acme", day(1, 50.0, "s1")).into(),
        of("globex", day(1, 5.0, "s2")).into(),
        link(1, "globex", Some("s2")),
        // Whose this is shows only in the link that waits with it.
        day(0, 6.0, "s2").into(),
    ];
    let ask = |world: &World, waiting: &[Fact]| {
        let store = &world.0.store;
        let owners = Owners::read(store, waiting, &agent(), UtcMs(NOON)).unwrap();
        let asked = Asked {
            views: store,
            agent: &agent(),
            here: store.id(),
            now: UtcMs(NOON),
            switched_to: None,
            owners: &owners,
            began: None,
            has_own: false,
        };
        (asked.limits().unwrap(), asked.session("s2").unwrap())
    };
    let behind = World::new(stored.clone());
    let all = World::new(stored.into_iter().chain(told.clone()));
    let answer = ask(&all, &[]);
    let levels = answer.0.windows.iter().map(|w| (&*w.account, w.percent));
    let expected = [("acme", 50.0), ("acme", 10.0), ("globex", 6.0)];
    assert_eq!(levels.collect::<Vec<_>>(), expected);
    assert_eq!(answer.0.windows[0].half_hour, Some(31.578_947));

    assert_ne!(ask(&behind, &[]), answer);
    let told = told.map(|mut fact| {
        match &mut fact {
            Fact::Limit(one) => one.writer = behind.0.store.id().clone(),
            Fact::Account(one) => one.writer = behind.0.store.id().clone(),
            _ => {}
        }
        fact
    });
    assert_eq!(ask(&behind, &told), answer);
    // And when it was stored after it was read there.
    behind.learn(told.clone());
    assert_eq!(ask(&behind, &told), answer);
}

#[test]
fn a_limit_of_one_model_binds_only_that() {
    let scoped = |label: Option<&str>, of_what: &str, scope: LimitScope| LimitReading {
        window: WindowId::new("scoped"),
        label: label.map(str::to_owned),
        scope_is_number: of_what.starts_with(char::is_numeric),
        scope,
        scope_of: Some(of_what.into()),
        ..of("acme", week(1, 99.0, "s1"))
    };
    let world = World::new([
        of("acme", week(1, 30.0, "s1")).into(),
        scoped(Some("claude-fable-5"), "1234", LimitScope::Model).into(),
        scoped(Some("w"), "opus", LimitScope::Model).into(),
        scoped(None, "77", LimitScope::Model).into(),
        scoped(None, "cli", LimitScope::Group).into(),
        scoped(None, "team", LimitScope::Pool).into(),
    ]);
    let windows = world.limits().windows;
    let names: Vec<_> = windows
        .iter()
        .map(|w| (&*w.id, &*w.label, w.counts.clone()))
        .collect();
    assert_eq!(
        names,
        [
            ("week", "w", Counts::Everything),
            (
                "scoped|1234|",
                "claude-fable-5",
                Counts::of("claude-fable-5")
            ),
            ("scoped||cli", "cli", Counts::Everything),
            ("scoped|opus|", "opus", Counts::of("opus")),
            ("scoped|77|", "weekly, one model", Counts::SomeModel),
        ]
    );
    let binding = |model: &str| {
        let model = Model::Named(model.into());
        let binding = windows.iter().filter(|w| model.is_bound_by(&w.counts));
        binding.map(|w| &*w.label).collect::<Vec<_>>()
    };
    assert_eq!(binding("claude-opus-5-5"), ["w", "cli", "opus"]);
    assert_eq!(binding("fable"), ["w", "claude-fable-5", "cli"]);
}

/// Review, findings 1 and 2, and the trial's third.
#[test]
fn a_number_is_no_name_and_belongs_to_its_model_for_good() {
    let numbered = |ago: i64, number: &str, model: Option<&str>, account: &str| LimitReading {
        window: WindowId::new("scoped"),
        label: model.map(str::to_owned),
        scope: LimitScope::Model,
        scope_of: Some(number.into()),
        scope_is_number: true,
        resets: Some(UtcMs(NOON + 50 * HOUR - ago * MINUTE)),
        ..of(account, week(ago, 99.0, "s1"))
    };
    let counts = |facts: &[LimitReading]| {
        let windows = World::new(facts.iter().cloned().map(Fact::from)).limits();
        let windows = windows.windows.into_iter();
        windows.map(|it| (it.label, it.counts)).collect::<Vec<_>>()
    };
    // Letters and figures that are in the name of every model.
    let weekly = "weekly, one model";
    let unknown = [
        numbered(1, "5", None, "acme"),
        numbered(1, "c5", None, "acme"),
    ];
    let told = counts(&unknown[..1]);
    assert_eq!(told, [(weekly.to_owned(), Counts::SomeModel)]);
    assert!(!Model::Named("claude-opus-5-5".into()).is_bound_by(&told[0].1));
    // Two that look the same are told apart, by no more than that takes.
    let alike = [
        numbered(1, "264d05e766ec", None, "acme"),
        numbered(1, "9a31f0", None, "acme"),
        numbered(1, "9a31f0", None, "globex"),
    ];
    let labels: Vec<_> = counts(&alike).into_iter().map(|(label, _)| label).collect();
    let two = [" (264d)", " (9a31)", ""].map(|end| format!("{weekly}{end}"));
    assert_eq!(labels, two);

    // A month ago, on another account, and for two versions of it.
    let month = 30 * 24 * 60;
    let seen = [
        numbered(month, "c5", Some("claude-opus-5"), "globex"),
        numbered(month - 60, "c5", Some("claude-opus-5-5"), "globex"),
        numbered(1, "c5", None, "acme"),
    ];
    let told = counts(&seen);
    let [(label, Counts::Models(names))] = &told[..] else {
        panic!("{told:?}")
    };
    assert_eq!(label, "claude-opus-5-5");
    assert_eq!(names[..], ["claude-opus-5", "claude-opus-5-5"]);
}

/// One source numbers the limit and knows the model that counted towards it. Another has
/// a name for it, and hears of it every few minutes.
#[test]
fn one_limit_that_two_sources_know_by_other_names_is_told_once() {
    let of_model = |ago, percent, what: &str, label: Option<&str>| LimitReading {
        window: WindowId::new("week_of_model"),
        scope: LimitScope::Model,
        scope_of: Some(what.into()),
        scope_is_number: what == "3",
        label: label.map(str::to_owned),
        ..of("one", week(ago, percent, "a"))
    };
    let named = |ago, percent| Fact::from(of_model(ago, percent, "Saga", None));
    let numbered = |label| Fact::from(of_model(5, 12.0, "3", label));
    let told = |facts: [Fact; 2]| {
        let limits = World::new(facts).limits();
        let told = limits.windows.into_iter();
        told.map(|it| (it.id, it.label, it.percent.round()))
            .collect::<Vec<_>>()
    };
    let saga = |percent| ("week_of_model|Saga|".to_owned(), "Saga".to_owned(), percent);
    let model = Some("model-saga-6");
    assert_eq!(told([named(3, 13.0), numbered(model)]), [saga(13.0)]);
    assert_eq!(told([named(8, 11.0), numbered(model)]), [saga(12.0)]);
    // Two, as far as anybody can tell.
    assert_eq!(told([named(3, 13.0), numbered(None)]).len(), 2);
    assert_eq!(
        told([named(3, 13.0), numbered(Some("model-ode-5"))]).len(),
        2
    );
}

/// A session hears neither, and the window that it tells of is the same one.
#[test]
fn what_only_a_list_says_stands_until_the_reset() {
    let listed = |ago, binding| LimitReading {
        source: SourceId::new("poll"),
        session: None,
        binding: Some(binding),
        severity: Some(if binding { "warning" } else { "normal" }.into()),
        ..of("one", day(ago, 40.0, ""))
    };
    let told = |readings: &[LimitReading]| {
        let world = World::new(readings.iter().cloned().map(Fact::from));
        let mut all = limits_now(&world.0.store, UtcMs(NOON)).unwrap();
        let reading = all.remove(0).reading;
        (reading.binding, reading.severity)
    };
    let heard = of("one", day(1, 41.0, "s1"));
    let warning = (Some(true), Some("warning".to_owned()));
    let normal = (Some(false), Some("normal".to_owned()));
    assert_eq!(told(std::slice::from_ref(&heard)), (None, None));
    assert_eq!(told(&[listed(9, true), heard.clone()]), warning);
    assert_eq!(
        told(&[listed(9, true), listed(5, false), heard.clone()]),
        normal
    );
    let of_the_day_before = LimitReading {
        resets: Some(UtcMs(NOON - 3 * HOUR)),
        ..listed(200, true)
    };
    assert_eq!(told(&[of_the_day_before, heard]), (None, None));
}

#[test]
fn a_login_has_the_plan_and_the_folder_that_were_said_last() {
    let said = |ago, account: &str, plan: &str, login: Option<&str>| {
        let Fact::Account(link) = moved(ago, account, None, Evidence::LoginFile) else {
            panic!()
        };
        Fact::from(AccountLink {
            login: login.map(pacer_domain::LoginId::new),
            plan: Some(plan.into()),
            ..link
        })
    };
    let world = World::new([
        said(50, "one", "Small", None),
        said(40, "one", "Large", None),
        link(30, "one", None),
        said(20, "two", "Small", Some("/w/two")),
        of("two", day(1, 5.0, "b")).into(),
    ]);
    let logins = world.limits().logins;
    let told: Vec<_> = logins
        .iter()
        .map(|it| (&*it.account, &*it.plan, it.active))
        .collect();
    assert_eq!(told, [("one", "Large", true), ("two", "Small", false)]);
    let of_folder = |folder| world.ask(|asked| Ok(asked.login_of_folder(folder)));
    assert_eq!(of_folder("/w/two").as_deref(), Some("two"));
    assert_eq!(of_folder("/w/three"), None);
    // The links alone say it.
    let store = &world.0.store;
    let links = store.account_links().unwrap().value;
    let logins = Owners::of_logins(&links, &[], &agent(), UtcMs(NOON));
    assert_eq!(
        logins.of_folder(store.id(), "/w/two").as_deref(),
        Some("two")
    );
    assert_eq!(logins.of_folder(store.id(), "/w/three"), None);
}

#[test]
fn models_are_told_only_when_the_requests_are_up_to_date() {
    let used = |id: &str, ago: i64, model: &str| {
        request(id, NOON - ago * MINUTE, model, "/work/acme").into()
    };
    let world = World::new([
        day(0, 40.0, "s1").into(),
        used("1", 200, "model-z"),
        used("2", 14, "model-a"),
        used("3", 0, "model-b"),
    ]);
    assert_eq!(world.session("s1").models, ["model-b", "model-a"]);
    // An answer came since, and the request it was for is not in the store.
    let behind = World::new([day(1, 41.0, "s1").into(), used("3", 5, "model-b")]);
    assert_eq!(behind.session("s1").models, [""; 0]);
}

#[test]
fn the_model_of_a_title_is_not_what_a_session_runs() {
    let used = |id: &str, model: &str, folder: Option<&str>| {
        let mut used = request(id, NOON, model, "");
        used.folder = folder.map(str::to_owned);
        Fact::from(used)
    };
    // As telemetry tells of one, before the first answer is there.
    let title = used("1", "small", None);
    let begun = World::new([day(0, 40.0, "s1").into(), title.clone()]);
    assert_eq!(begun.session("s1").models, [""; 0]);
    let answer = used("2", "large", Some("/work/acme"));
    let later = World::new([day(0, 40.0, "s1").into(), title.clone(), answer]);
    assert_eq!(later.session("s1").models, ["large"]);

    // Nor does it show that the transcript was read up to now.
    let mut old = request("3", NOON - 5 * MINUTE, "large", "/work/acme");
    old.session = Some(SessionId::new("s1"));
    let behind = World::new([day(0, 40.0, "s1").into(), title, old.into()]);
    assert_eq!(behind.session("s1").models, [""; 0]);
}

/// Until a request of now tells what it runs: it was quiet, and the one that asks is stored
/// seconds later. The store has it before any transcript is read again, as when the daemon begins.
#[test]
fn a_session_that_was_quiet_ran_these_when_it_was_last_at_work() {
    let used = |id: &str, ago: i64, model: &str| {
        request(id, NOON - ago * MINUTE, model, "/work/acme").into()
    };
    let last = |facts: Vec<Fact>| {
        let its = World::new(facts).session("s1");
        assert_eq!(its.models, [""; 0]);
        its.last_models
    };
    // An hour of quiet, and then ten days.
    let before = || used("1", 200, "model-a");
    assert_eq!(last(vec![before(), used("2", 65, "model-b")]), ["model-b"]);
    let long_ago = 10 * 24 * 60;
    assert_eq!(last(vec![used("1", long_ago, "model-a")]), ["model-a"]);
    // It was told of limits just now, and its last request that is stored is older.
    let told = || day(0, 40.0, "s1").into();
    let behind = vec![told(), before(), used("2", 5, "model-b")];
    assert_eq!(last(behind), ["model-b"]);
    // So it is with what it ran a quarter of an hour before that.
    let behind = vec![told(), used("1", 29, "model-a"), used("2", 16, "model-b")];
    assert_eq!(last(behind), ["model-b", "model-a"]);
    // Several at once stay several: nothing says which one asks now.
    let several = vec![
        used("1", 200, "model-z"),
        used("2", 74, "model-a"),
        used("3", 65, "model-b"),
        used("4", 64, "model-a"),
    ];
    assert_eq!(last(several), ["model-a", "model-b"]);
    // So they do where that quarter of an hour is a day ago.
    let a_day_ago = vec![
        used("1", 24 * 60 + 5, "model-a"),
        used("2", 24 * 60, "model-b"),
    ];
    assert_eq!(last(a_day_ago), ["model-b", "model-a"]);
    // Nobody asks what it ran where its requests tell what it runs.
    let at_work = World::new([before(), used("2", 0, "model-b")]).session("s1");
    assert_eq!(at_work.models, ["model-b"]);
    assert_eq!(at_work.last_models, [""; 0]);
}

#[test]
fn what_a_session_ran_last_is_its_own_work() {
    // The title of a session, which telemetry tells of first.
    let title = |ago: i64| {
        let mut title = request("1", NOON - ago * MINUTE, "small", "");
        title.folder = None;
        Fact::from(title)
    };
    let told = || Fact::from(day(0, 40.0, "s1"));
    let begun = World::new([told(), title(0)]).session("s1");
    assert_eq!((begun.models, begun.last_models), (vec![], vec![]));
    let work = request("2", NOON - 90 * MINUTE, "large", "/work/acme");
    let quiet = World::new([told(), work.clone().into(), title(60)]).session("s1");
    assert_eq!(quiet.last_models, ["large"]);
    // Nor is it another session's.
    let mut other = work;
    other.session = Some(SessionId::new("s2"));
    let world = World::new([told(), other.into()]);
    assert_eq!(world.session("s1").last_models, [""; 0]);
    assert_eq!(world.ask(|asked| asked.session("s3")), None);
}

#[test]
fn the_other_accounts_have_levels_of_their_own() {
    let other = |ago, percent| of("globex", week(ago, percent, "s2"));
    let world = World::new(
        [
            of("acme", week(5, 50.0, "s1")),
            other(200, 30.0),
            other(50, 40.0),
            other(40, 42.0),
            // It comes late, and says what was before.
            of("globex", week(39, 40.0, "s3")),
            other(1, 60.0),
            of("globex", day(30, 7.0, "s2")),
            LimitReading {
                scope: LimitScope::Model,
                scope_of: Some("Saga".into()),
                ..other(30, 9.0)
            },
        ]
        .map(Fact::from),
    );
    let time = UtcMs(NOON - 60 * MINUTE)..UtcMs(NOON - 10 * MINUTE);
    let acme = AccountId::in_realm("acme.com", "acme");
    let found = levels_elsewhere(&world.0.store, &agent(), &acme, &time).unwrap();
    let told: Vec<_> = found
        .iter()
        .map(|it| {
            let levels = it.levels.iter();
            let levels: Vec<_> = levels.map(|it| (NOON - it.at.0) / MINUTE).collect();
            (it.limit.window.as_str(), it.length_ms / HOUR, levels)
        })
        .collect();
    assert_eq!(
        told,
        [("day", 5, vec![30]), ("week", 168, vec![50, 40, 39])]
    );
    assert!((found[1].levels[2].percent - 42.0).abs() < 1e-9);
}
