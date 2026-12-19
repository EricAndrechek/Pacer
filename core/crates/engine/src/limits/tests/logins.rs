//! Whose a reading is when it names nobody, and what a wrong clock or a missing date
//! makes of it.

use super::*;

/// The windows of another login reset at other moments.
fn later(reading: LimitReading) -> LimitReading {
    LimitReading {
        resets: reading.resets.map(|at| UtcMs(at.0 + HOUR)),
        ..reading
    }
}

/// Of a session whose answers the plugin does not hear.
fn unheard(reading: LimitReading) -> LimitReading {
    LimitReading {
        unheard: true,
        source: SourceId::new("plugin-usage"),
        ..reading
    }
}

fn undated(reading: LimitReading) -> LimitReading {
    LimitReading {
        undated: true,
        ..reading
    }
}

/// Review, finding 3: the person signed in to another account under a session that runs, and
/// only its statusline says so.
#[test]
fn a_session_is_not_on_its_account_when_the_windows_end_at_another_time() {
    let acme = [
        of("acme", day(40, 99.0, "s1")).into(),
        of("acme", week(40, 60.0, "s1")).into(),
        link(40, "acme", Some("s1")),
    ];
    let of_another = [
        later(day(5, 3.0, "s1")).into(),
        later(week(5, 8.0, "s1")).into(),
    ];
    let world = World::new(acme.clone().into_iter().chain(of_another.clone()));
    let levels = ["acme d 99", "acme w 60", " d 3", " w 8"];
    let mut found = world.levels();
    found.sort_by_key(|level| levels.iter().position(|it| it == level));
    assert_eq!(found, levels);
    assert_eq!(world.session("s1").account.as_deref(), Some(""));
    // Others on that account are not moved by it.
    world.learn([link(300, "acme", Some("s2"))]);
    assert_eq!(world.session("s2").account.as_deref(), Some("acme"));

    // What it said before it changed stays where it was.
    let before = [day(30, 99.5, "s1").into(), week(30, 61.0, "s1").into()];
    let world = World::new(acme.into_iter().chain(of_another).chain(before));
    assert!(world.levels().contains(&"acme w 61".to_owned()));

    // It is Globex's, as soon as Globex was heard of.
    world.learn([
        of("globex", later(day(20, 2.0, "s3"))).into(),
        of("globex", later(week(20, 8.0, "s3"))).into(),
    ]);
    assert_eq!(world.session("s1").account.as_deref(), Some("globex"));
    let levels = world.levels();
    assert!(levels.contains(&"globex d 3".to_owned()), "{levels:?}");
    assert_eq!(levels.len(), 4);
}

/// Claude Desktop's: who signs in to Claude Code since then changes nothing.
#[test]
fn a_session_with_a_login_of_its_own_does_not_follow_the_machine() {
    let of = |evidence| {
        let world = World::new([
            moved(90, "acme", None, Evidence::LoginFile),
            moved(60, "acme", Some("s1"), evidence),
            moved(30, "globex", None, Evidence::Switcher),
        ]);
        let session = world.session("s1");
        (session.account.unwrap(), session.since)
    };
    let switched = Some(UtcMs(NOON - 30 * MINUTE));
    assert_eq!(of(Evidence::Response), ("globex".to_owned(), switched));
    assert_eq!(of(Evidence::SessionRecord), ("acme".to_owned(), None));
}

/// The server writes the same moment a little differently each time.
#[test]
fn a_moment_that_jitters_is_the_same() {
    let jitter = |reading: LimitReading| LimitReading {
        resets: reading.resets.map(|at| UtcMs(at.0 - 1_013)),
        ..reading
    };
    let world = World::new([
        of("acme", day(40, 50.0, "s1")).into(),
        of("acme", week(40, 60.0, "s1")).into(),
        link(40, "acme", Some("s1")),
        jitter(day(5, 55.0, "s1")).into(),
        jitter(week(5, 61.0, "s1")).into(),
    ]);
    assert_eq!(world.levels(), ["acme d 55", "acme w 61"]);
    assert_eq!(world.session("s1").account.as_deref(), Some("acme"));
}

/// A provider that gives all limits back starts new windows. The account says so itself.
#[test]
fn an_account_whose_windows_began_anew_is_still_one() {
    let world = World::new([
        of("acme", day(40, 99.0, "s1")).into(),
        of("acme", week(40, 99.0, "s1")).into(),
        link(40, "acme", Some("s1")),
        day(38, 99.0, "s1").into(),
        later(of(
            "acme",
            LimitReading {
                length_ms: Some(2 * HOUR),
                ..day(5, 1.0, "s2")
            },
        ))
        .into(),
    ]);
    assert_eq!(world.session("s1").account.as_deref(), Some("acme"));
    assert_eq!(world.levels(), ["acme d 1", "acme w 99"]);
}

/// Review, finding 3: the plugin tells of limits without an account only when it hears no
/// answers any more.
#[test]
fn a_session_that_is_not_heard_has_lost_its_account() {
    let facts = [
        of("acme", day(40, 5.0, "s1")).into(),
        of("acme", week(40, 6.0, "s1")).into(),
        link(40, "acme", Some("s1")),
        unheard(later(day(5, 99.0, "s1"))).into(),
        unheard(later(week(5, 40.0, "s1"))).into(),
    ];
    let world = World::new(facts.clone());
    assert_eq!(world.session("s1").account.as_deref(), Some(""));
    let levels = world.levels();
    assert!(levels.contains(&" d 99".to_owned()), "{levels:?}");
    assert!(levels.contains(&"acme d 5".to_owned()), "{levels:?}");
    // Also while all of it waits to be stored.
    let [first, second, third, rest @ ..] = facts;
    let behind = World::new([first, second, third]);
    let here = behind.0.store.id().clone();
    let waiting = rest.map(|mut fact| {
        if let Fact::Limit(reading) = &mut fact {
            reading.writer = here.clone();
        }
        fact
    });
    let store = &behind.0.store;
    let owners = Owners::read(store, &waiting, &agent(), UtcMs(NOON)).unwrap();
    let told = owners.told_by(&SessionId::new("s1"));
    assert_eq!(told, Some((String::new(), UtcMs(NOON - 5 * MINUTE))));
    // An answer that is heard again says whose it is.
    world.learn([link(1, "acme", Some("s1"))]);
    assert_eq!(world.session("s1").account.as_deref(), Some("acme"));
}

/// Review, finding 14: many short windows begin with the hour.
#[test]
fn two_logins_are_one_only_when_the_week_agrees() {
    let acme = [
        Fact::from(of("acme", day(9, 10.0, "s1"))),
        of("acme", week(9, 20.0, "s1")).into(),
    ];
    let short_one = |other: Option<LimitReading>| {
        let told = [Some(day(1, 99.0, "s3")), other];
        let told = told.into_iter().flatten().map(Fact::from);
        World::new(acme.clone().into_iter().chain(told))
    };
    let whose = |world: &World| world.session("s3").account.unwrap();
    assert_eq!(whose(&short_one(Some(later(week(1, 50.0, "s3"))))), "");
    // Nobody knows about the week, and the account has one.
    assert_eq!(whose(&short_one(None)), "");
    let levels = [" d 99", "acme d 10", "acme w 20"];
    assert_eq!(short_one(None).levels(), levels);
    assert_eq!(whose(&short_one(Some(week(1, 21.0, "s3")))), "acme");
    // Neither has another window.
    let world = World::new([
        of("acme", day(9, 10.0, "s1")).into(),
        day(1, 12.0, "s3").into(),
    ]);
    assert_eq!(world.levels(), ["acme d 12"]);
    // The week alone is enough.
    let world = World::new(acme.into_iter().chain([week(1, 23.0, "s3").into()]));
    assert_eq!(world.levels(), ["acme d 10", "acme w 23"]);
}

/// A window that ends says nothing against the others, and neither does one that only begins
/// to be told of.
#[test]
fn a_login_without_a_name_goes_on_through_its_windows() {
    let ended = |reading: LimitReading| LimitReading {
        resets: Some(UtcMs(NOON - HOUR)),
        ..reading
    };
    let world = World::new([
        ended(day(200, 40.0, "s1")).into(),
        ended(week(190, 98.0, "s1")).into(),
        ended(day(180, 60.0, "s1")).into(),
        day(50, 5.0, "s1").into(),
        day(20, 10.0, "s1").into(),
        week(20, 1.0, "s1").into(),
        week(1, 2.0, "s1").into(),
    ]);
    assert_eq!(world.levels(), [" d 10", " w 2"]);
    assert_eq!(world.limits().logins.len(), 1);
}

/// Two logins without a name are two all the same: one that has room says nothing about the
/// one that has none.
#[test]
fn logins_without_a_name_are_told_apart() {
    let world = World::new([
        day(30, 99.0, "s1").into(),
        week(30, 70.0, "s1").into(),
        later(day(5, 3.0, "s2")).into(),
        later(week(5, 4.0, "s2")).into(),
    ]);
    let of = |session: &str| world.session(session).account.unwrap();
    assert_eq!([of("s1"), of("s2")], ["unnamed2", ""]);
    let limits = world.ask(|asked| asked.limits());
    let levels = limits.windows.iter().map(|w| (&*w.account, w.percent));
    let expected = [("", 3.0), ("", 4.0), ("unnamed2", 99.0), ("unnamed2", 70.0)];
    assert_eq!(levels.collect::<Vec<_>>(), expected);
    // Nothing else says which one the machine is on.
    let active = limits.logins.iter().find(|login| login.active);
    assert_eq!(active.unwrap().account, "");
    assert_eq!(world.shown().len(), 2, "the one heard last");
}

/// What a session said of the limits of one login tells nothing of the next one it is on,
/// also when not all of them are told of there.
#[test]
fn a_session_on_another_login_begins_anew() {
    let of_s2 = |ago: i64, percent: f64| {
        let both = [day(ago, percent, "s2"), week(ago, percent, "s2")];
        both.map(|reading| Fact::from(unheard(later(reading))))
    };
    let others = |world: &World| {
        let limits = world.ask(|asked| asked.limits());
        let levels = limits.windows.iter().map(|w| (&*w.account, w.percent));
        levels.filter(|(_, percent)| *percent != 10.0).count()
    };
    // From an account.
    let acme = [
        of("acme", day(40, 10.0, "s1")).into(),
        of("acme", week(40, 10.0, "s1")).into(),
        link(40, "acme", Some("s1")),
    ];
    let world = World::new(acme.into_iter().chain(of_s2(30, 20.0)));
    world.learn([unheard(later(week(20, 30.0, "s1"))).into()]);
    world.learn(of_s2(1, 99.0));
    assert_eq!(world.session("s1").account.as_deref(), Some(""));
    assert_eq!(others(&world), 2, "the two of one login");
    // And from a login that nobody named.
    let first = [day(40, 10.0, "s1"), week(40, 10.0, "s1")];
    let world = World::new(first.map(|reading| unheard(reading).into()));
    world.learn(of_s2(30, 20.0));
    world.learn([unheard(later(week(20, 30.0, "s1"))).into()]);
    world.learn(of_s2(1, 99.0));
    assert_eq!(world.session("s1").account.as_deref(), Some(""));
    assert_eq!(others(&world), 2, "the two of one login");
}

/// Found by random days (`gate/tests/truth.rs` in the crate `pacer`).
#[test]
fn a_session_that_went_to_another_login_still_told_of_the_one_before() {
    let both = |ago: i64, percent: f64, session: &str| {
        [day(ago, percent, session), week(ago, percent, session)]
    };
    let world = World::new(
        [both(150, 81.0, "s2"), both(140, 99.0, "s1")]
            .concat()
            .into_iter()
            .map(Fact::from),
    );
    world.learn(both(3, 7.0, "s1").map(|reading| later(reading).into()));
    let limits = world.ask(|asked| asked.limits());
    let days = limits.windows.iter().filter(|window| window.label == "d");
    let days: Vec<_> = days.map(|w| (&*w.account, w.percent)).collect();
    assert_eq!(days, [("", 7.0), ("unnamed2", 99.0)]);
    assert_eq!(world.session("s2").account.as_deref(), Some("unnamed2"));
}

/// Its own login has no window that is open now, so that nothing is known of it. What it
/// said long ago on another one does not make it that one's.
#[test]
fn a_session_whose_windows_are_over_is_not_on_the_login_before() {
    let over = |reading: LimitReading| LimitReading {
        resets: Some(UtcMs(NOON - MINUTE)),
        ..reading
    };
    let world = World::new([
        of("acme", day(200, 10.0, "s1")).into(),
        of("acme", week(200, 10.0, "s1")).into(),
        link(200, "acme", Some("s1")),
        unheard(over(day(60, 20.0, "s1"))).into(),
        unheard(over(week(60, 20.0, "s1"))).into(),
        of("acme", day(5, 99.0, "s2")).into(),
        link(5, "acme", Some("s2")),
    ]);
    assert_eq!(world.levels(), ["acme d 99", "acme w 10"]);
    assert_eq!(world.ask(|asked| asked.session("s1")), None);
    // Nor does what has no date, and was shown before that.
    let world = World::new([
        of("acme", day(5, 99.0, "s2")).into(),
        of("acme", week(5, 10.0, "s2")).into(),
        link(5, "acme", Some("s2")),
        undated(day(200, 10.0, "s1")).into(),
        undated(week(200, 10.0, "s1")).into(),
        over(day(60, 20.0, "s1")).into(),
        over(week(60, 20.0, "s1")).into(),
    ]);
    assert_eq!(world.ask(|asked| asked.session("s1")), None);
}

/// Review, finding 5: a statusline that is drawn again after a restart.
#[test]
fn a_reading_without_a_date_lowers_nothing() {
    let world = World::new([
        of("acme", day(20, 99.0, "s1")).into(),
        link(20, "acme", Some("s1")),
        undated(day(1, 40.0, "s1")).into(),
    ]);
    assert_eq!(world.levels(), ["acme d 99"]);
    assert_eq!(world.limits().windows[0].read_ago, Some(20 * 60));
    world.learn([undated(day(0, 99.5, "s1")).into()]);
    assert_eq!(world.limits().windows[0].percent, 99.5);
    // With nothing else it is all there is.
    let world = World::new([undated(day(1, 40.0, "s1")).into()]);
    assert_eq!(world.levels(), [" d 40"]);
}

/// Without a daemon, an old Claude Code gives none of them a date. The login that the
/// machine is on is then the one whose level moved last, or that was met last, but not the
/// one that was drawn last.
#[test]
fn an_idle_session_does_not_bring_its_login_back() {
    let world = World::new([
        undated(day(60, 40.0, "s1")).into(),
        undated(later(day(20, 99.0, "s2"))).into(),
        undated(day(10, 40.0, "s1")).into(),
    ]);
    let active = |world: &World| world.ask(|asked| asked.limits()).windows[0].percent;
    assert_eq!(active(&world), 99.0);
    world.learn([undated(day(2, 41.0, "s1")).into()]);
    assert_eq!(active(&world), 41.0);
    world.learn([later(day(1, 99.0, "s3")).into()]);
    assert_eq!(active(&world), 99.0);
}

/// Of who is signed in nobody knows more than that it can be another one.
#[test]
fn a_login_that_is_not_known_is_not_the_one_that_was_there_before() {
    let world = World::new([
        of("acme", day(60, 99.0, "s1")).into(),
        moved(60, "acme", None, Evidence::LoginFile),
    ]);
    let active = |world: &World| {
        let logins = world.limits().logins.into_iter();
        logins.map(|it| (it.account, it.active)).collect::<Vec<_>>()
    };
    assert_eq!(active(&world), [("acme".to_owned(), true)]);
    world.learn([moved(30, "", None, Evidence::LoginFile)]);
    assert_eq!(active(&world), [("acme".to_owned(), false)]);
    assert!(world.ask(|asked| Ok(asked.default_login())).is_none());
    // Somebody asked the server about a login that lies there.
    let asked = LimitReading {
        session: None,
        ..of("acme", day(20, 99.0, "s1"))
    };
    world.learn([asked.into()]);
    assert_eq!(active(&world), [("acme".to_owned(), false)]);
    // A session says whose it is.
    world.learn([of("acme", day(10, 99.0, "s1")).into()]);
    assert_eq!(active(&world), [("acme".to_owned(), true)]);
    assert!(world.ask(|asked| Ok(asked.default_login())).is_none());
}

/// A session that nothing hears but its statusline, before and after somebody signed in.
#[test]
fn limits_after_a_login_that_is_not_known_are_not_the_ones_before() {
    let world = World::new([
        moved(60, "acme", None, Evidence::LoginFile),
        of("acme", day(60, 99.0, "s0")).into(),
        day(50, 99.0, "s1").into(),
        moved(30, "", None, Evidence::LoginFile),
        later(day(20, 3.0, "s1")).into(),
    ]);
    let limits = world.limits();
    let levels = limits.windows.iter().map(|it| (&*it.account, it.percent));
    assert_eq!(levels.collect::<Vec<_>>(), [("", 3.0), ("acme", 99.0)]);
    let active = limits.logins.iter().map(|it| (&*it.account, it.active));
    assert_eq!(active.collect::<Vec<_>>(), [("", true), ("acme", false)]);
    let session = world.ask(|asked| asked.session("s1")).unwrap();
    assert_eq!(session.account.as_deref(), Some(""));
}

/// What it shows can be from before its account was known, or from after it changed.
#[test]
fn a_reading_without_a_date_puts_the_account_in_doubt() {
    let world = World::new([
        of("acme", day(20, 10.0, "s1")).into(),
        of("acme", week(20, 10.0, "s1")).into(),
        link(20, "acme", Some("s1")),
        undated(later(day(1, 99.0, "s1"))).into(),
        undated(later(week(1, 40.0, "s1"))).into(),
    ]);
    let session = world.session("s1");
    assert_eq!(session.account.as_deref(), Some("acme"));
    assert_eq!(session.may_still_bill, [""]);
}

/// Found by random days: what it said then is dated before everything else.
#[test]
fn a_clock_that_was_behind_makes_no_second_login() {
    let next = |reading: LimitReading| LimitReading {
        resets: Some(UtcMs(NOON + 4 * HOUR + 30 * MINUTE)),
        ..reading
    };
    let over = |reading: LimitReading| LimitReading {
        resets: Some(UtcMs(NOON - 40 * MINUTE)),
        ..reading
    };
    // The window began half an hour ago, and this is dated when the one before was open.
    let behind = 300;
    let world = World::new([
        over(day(320, 60.0, "s2")).into(),
        week(320, 80.0, "s2").into(),
        next(day(behind, 2.0, "s1")).into(),
        week(behind, 99.0, "s1").into(),
        next(day(3, 5.0, "s3")).into(),
        week(3, 99.0, "s3").into(),
    ]);
    assert_eq!(world.levels(), [" d 5", " w 99"]);
    assert_eq!(world.session("s2").account.as_deref(), Some(""));
}

/// Review, finding 7.
#[test]
fn a_clock_that_was_ahead_is_not_believed_when_its_time_has_come() {
    let world = World::new([
        of("acme", day(100, 50.0, "s1")).into(),
        link(100, "acme", Some("s1")),
    ]);
    // For a moment it was more than an hour later.
    world.learn([
        of("acme", day(1, 20.0, "s1")).into(),
        link(1, "globex", Some("s1")),
    ]);
    let says = |ago: i64| {
        let mut ledger = world.0.store.writer(WriterRole::Command).unwrap();
        let now = UtcMs(NOON - ago * MINUTE);
        ledger.clock_says(now, &world.0.rules).unwrap();
    };
    says(90);
    world.learn([
        of("acme", day(60, 99.0, "s1")).into(),
        link(60, "acme", Some("s1")),
    ]);
    says(0);
    assert_eq!(world.levels(), ["acme d 99"]);
    assert_eq!(world.session("s1").account.as_deref(), Some("acme"));
}
