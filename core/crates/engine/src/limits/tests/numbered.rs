//! A limit of one model that one source names and another only numbers.

use super::*;

const NUMBER: &str = "264d05e766ec";

/// Of one model, for a week.
fn of_model(ago: i64, percent: f64, what: &str) -> LimitReading {
    LimitReading {
        window: WindowId::new("week_of_model"),
        label: None,
        scope: LimitScope::Model,
        scope_of: Some(what.into()),
        ..of("acme", week(ago, percent, "s1"))
    }
}

/// As the plugin hears it in the answer to another model.
fn numbered(ago: i64, percent: f64, number: &str) -> LimitReading {
    LimitReading {
        scope_is_number: true,
        ..of_model(ago, percent, number)
    }
}

/// From a source that was asked for the limits of the account and lists them all.
fn listed(reading: LimitReading) -> LimitReading {
    LimitReading {
        session: None,
        source: SourceId::new("poll"),
        refusing: None,
        ..reading
    }
}

fn named(ago: i64, percent: f64, name: &str) -> LimitReading {
    listed(LimitReading {
        label: Some(name.into()),
        ..of_model(ago, percent, name)
    })
}

fn ends(hours: i64, reading: LimitReading) -> LimitReading {
    LimitReading {
        resets: Some(UtcMs(NOON + hours * HOUR)),
        ..reading
    }
}

/// Which model the number is of was seen in this answer, and holds from then on.
fn seen(reading: LimitReading) -> LimitReading {
    LimitReading {
        label: Some("model-saga-6".into()),
        ..reading
    }
}

/// Of a week that ended `ago` minutes ago, or of the one after it.
fn ended(ago: i64, reading: LimitReading) -> LimitReading {
    LimitReading {
        resets: Some(UtcMs(NOON - ago * MINUTE)),
        ..reading
    }
}

fn after(ago: i64, reading: LimitReading) -> LimitReading {
    LimitReading {
        resets: Some(UtcMs(NOON - ago * MINUTE + 7 * 24 * HOUR)),
        ..reading
    }
}

/// As whoever was asked for all limits lists one that nobody has used yet: it has not begun.
fn unused(ago: i64, name: &str) -> LimitReading {
    LimitReading {
        source: SourceId::new("usage-endpoint"),
        resets: None,
        ..named(ago, 0.0, name)
    }
}

fn world(readings: &[LimitReading]) -> World {
    World::new(readings.iter().cloned().map(Fact::from))
}

const NAMELESS: &str = "acme weekly, one model 5";

/// What stops a caller that says this of its model.
fn stops(world: &World, model: &Model) -> Vec<String> {
    let windows = world.limits().windows.into_iter();
    let full = windows.filter(|it| it.refusing || it.percent >= 98.0);
    let binding = full.filter(|it| model.is_bound_by(&it.counts) && !it.is_due());
    binding.map(|it| it.label).collect()
}

fn model(name: &str) -> Model {
    Model::Named(name.into())
}

/// Found on a Mac: "Saga 6%  weekly, one model 5%".
#[test]
fn it_is_told_once_where_it_can_be_no_other() {
    let heard_first = [
        listed(of("acme", week(2, 30.0, ""))),
        numbered(9, 5.0, NUMBER),
        named(2, 6.0, "Saga"),
    ];
    assert_eq!(world(&heard_first).levels(), ["acme w 30", "acme Saga 6"]);
    // The level is what was said last, as for two sources of any limit.
    let heard_last = [named(9, 6.0, "Saga"), numbered(2, 7.0, NUMBER)];
    let told = world(&heard_last);
    assert_eq!(told.levels(), ["acme Saga 7"]);
    let window = &told.limits().windows[0];
    assert_eq!(window.id, "week_of_model|Saga|");
    assert_eq!(window.counts, Counts::of("Saga"));
    // Nothing is kept of it as known of the number.
    assert_eq!(told.0.store.limit_models().unwrap().value, []);

    // Another account has limits of its own, and another number for what is not listed there.
    let globex = LimitReading {
        account: Some(AccountId::in_realm("acme.com", "globex")),
        ..numbered(2, 5.0, NUMBER)
    };
    told.learn([globex.into()]);
    let levels = ["acme Saga 7", "globex weekly, one model 5"];
    assert_eq!(told.levels(), levels);
}

/// Whoever only passes on what a session heard does not list them all.
#[test]
fn a_name_that_a_session_heard_excludes_no_other() {
    let heard = LimitReading {
        session: Some(SessionId::new("s2")),
        ..named(2, 6.0, "Saga")
    };
    let told = world(&[heard, numbered(9, 5.0, NUMBER)]);
    assert_eq!(told.levels(), ["acme Saga 6", NAMELESS]);
}

#[test]
fn nothing_is_guessed_between_two() {
    let told = |more: &[LimitReading]| {
        let both = [numbered(9, 5.0, NUMBER), named(2, 6.0, "Saga")];
        let mut levels = world(&[&both, more].concat()).levels();
        levels.retain(|level| level.contains("Saga") || level.contains("one model"));
        levels
    };
    assert_eq!(told(&[]), ["acme Saga 6"]);
    let two = ["acme Saga 6", NAMELESS];
    // Two names, by one source or by two, also where the other is called another way.
    assert_eq!(told(&[named(2, 1.0, "Ode")]), two);
    let by_another = LimitReading {
        source: SourceId::new("switcher"),
        ..named(5, 1.0, "Ode")
    };
    assert_eq!(told(&[by_another]), two);
    let other_week = LimitReading {
        window: WindowId::new("week_of_ode"),
        ..named(2, 1.0, "Ode")
    };
    assert_eq!(told(&[other_week]), two);
    // One that is not in use yet does not say when it ends.
    let unused = LimitReading {
        resets: None,
        ..named(2, 0.0, "Ode")
    };
    assert_eq!(told(&[unused]), two);
    // One of which the list does not say what it is of.
    let no_name = LimitReading {
        scope: LimitScope::Account,
        scope_of: None,
        length_ms: None,
        ..named(2, 1.0, "Ode")
    };
    assert_eq!(told(&[no_name]), two);
    // It ends at another time, so it is no choice.
    assert_eq!(told(&[ends(60, named(2, 1.0, "Ode"))]), ["acme Saga 6"]);
    // It was listed once, and is not any more.
    assert_eq!(told(&[named(8, 1.0, "Ode")]), ["acme Saga 6"]);

    // Two numbers.
    let levels = told(&[numbered(9, 1.0, "9a31f0")]);
    let start = |number: &str| format!("acme weekly, one model ({number})");
    let expected = [
        "acme Saga 6".to_owned(),
        format!("{} 5", start("264d")),
        format!("{} 1", start("9a31")),
    ];
    assert_eq!(levels, expected);
    // Saga has another number, heard on another account. So this one is of something else.
    let seen = LimitReading {
        account: Some(AccountId::in_realm("acme.com", "globex")),
        label: Some("model-saga-6".into()),
        ..numbered(600, 1.0, "9a31f0")
    };
    let levels = told(&[seen]);
    assert_eq!(levels[..2], two);
}

/// What a source said of the limits before does not count when it says something else now.
#[test]
fn a_guess_does_not_outlive_what_it_came_from() {
    let told = world(&[numbered(9, 5.0, NUMBER), named(8, 6.0, "Saga")]);
    assert_eq!(told.levels(), ["acme Saga 6"]);
    // The list has it no more. Its own level is still the last that anyone heard.
    told.learn([listed(of("acme", week(3, 30.0, ""))).into()]);
    assert_eq!(told.levels(), ["acme w 30", "acme Saga 6", NAMELESS]);

    // A model that was seen with the number settles it, whatever is listed.
    let seen = |name: &str| LimitReading {
        label: Some(name.into()),
        ..numbered(1, 8.0, NUMBER)
    };
    told.learn([seen("model-saga-6").into()]);
    assert_eq!(told.levels(), ["acme w 30", "acme Saga 8"]);
    let other = world(&[named(8, 6.0, "Saga"), seen("model-ode-5")]);
    assert_eq!(other.levels(), ["acme Saga 6", "acme model-ode-5 8"]);
}

#[test]
fn of_a_window_that_ended_only_the_same_one_is_meant() {
    let before = |ago| ends(-1, numbered(ago, 5.0, NUMBER));
    // Nothing was said since it ended.
    let told = world(&[before(90), ends(-1, named(80, 6.0, "Saga"))]);
    let windows = told.limits().windows;
    assert_eq!(windows.len(), 1);
    assert!(windows[0].is_due());
    assert_eq!(windows[0].label, "Saga");
    // The next one began, and only one of the two sources has told of it.
    let told = world(&[before(90), named(2, 1.0, "Saga")]);
    let windows = told.limits().windows;
    let windows: Vec<_> = windows.iter().map(|it| (&*it.label, it.is_due())).collect();
    assert_eq!(windows, [("Saga", false), ("weekly, one model", true)]);
    let told = world(&[ends(-1, named(80, 6.0, "Saga")), numbered(2, 1.0, NUMBER)]);
    let windows = told.limits().windows;
    let windows: Vec<_> = windows.iter().map(|it| (&*it.label, it.is_due())).collect();
    assert_eq!(windows, [("Saga", true), ("weekly, one model", false)]);
}

/// Seen on a Mac: 6 s after a reset a session told of the next week by its number, and until all
/// limits were asked for two minutes later there were two, "Saga 72%" and "model-saga-6 0%".
#[test]
fn the_next_window_takes_the_place_of_the_one_that_ended() {
    let one = |told: &World| {
        let windows = told.limits().windows;
        assert_eq!(windows.len(), 1, "{windows:?}");
        assert!(!windows[0].is_due());
        assert_eq!(windows[0].id, "week_of_model|Saga|");
        assert_eq!(windows[0].counts, Counts::of("Saga"));
        told.levels()
    };
    // Before the reset the two were one. After it, whoever tells first tells for both.
    let old = [
        ended(2, named(60, 72.0, "Saga")),
        ended(2, seen(numbered(50, 72.0, NUMBER))),
    ];
    let by_number = after(2, numbered(1, 0.0, NUMBER));
    let by_name = after(2, named(1, 1.0, "Saga"));
    let told = |more: &[&LimitReading]| {
        let more: Vec<_> = more.iter().map(|it| (*it).clone()).collect();
        world(&[&old[..], &more].concat())
    };
    assert_eq!(one(&told(&[&by_number])), ["acme Saga 0"]);
    assert_eq!(one(&told(&[&by_name])), ["acme Saga 1"]);
    assert_eq!(one(&told(&[&by_name, &by_number])), ["acme Saga 1"]);
    assert_eq!(one(&told(&[&unused(1, "Saga")])), ["acme Saga 0"]);
    // The clock here is a second behind, so that the first word of it is from before the reset.
    let early = LimitReading {
        at: UtcMs(NOON - 2 * MINUTE - 1_000),
        ..by_number.clone()
    };
    assert_eq!(one(&told(&[&early])), ["acme Saga 0"]);
    // Of two that list them, one says again what stood before the reset.
    let of_another = LimitReading {
        source: SourceId::new("switcher"),
        ..ended(2, named(40, 72.0, "Saga"))
    };
    // The reset that it says is half a second later, as each answer says it a little otherwise.
    let late = LimitReading {
        resets: Some(UtcMs(NOON - 2 * MINUTE + 500)),
        ..named(0, 72.0, "Saga")
    };
    let told_late = told(&[&of_another, &by_number, &late]);
    assert_eq!(one(&told_late), ["acme Saga 0"]);

    // Where nobody has seen whose the number is, there are two.
    let guessed = world(&[old[0].clone(), by_number]);
    assert_eq!(guessed.levels(), ["acme Saga 72", NAMELESS_0]);
}

const NAMELESS_0: &str = "acme weekly, one model 0";

/// Nobody may ask a model whose week is full, so nobody hears by its number that the provider
/// gave it back, and the old one would stop the model until the old reset.
#[test]
fn a_week_given_back_early_takes_the_place_of_the_old_one() {
    let saga = model("model-saga-6");
    let full = ends(48, seen(numbered(30, 99.0, NUMBER)));
    assert_eq!(
        stops(&world(std::slice::from_ref(&full)), &saga),
        ["model-saga-6"]
    );
    for given_back in [ends(7 * 24, named(1, 0.0, "Saga")), unused(1, "Saga")] {
        let told = world(&[full.clone(), given_back]);
        assert_eq!(told.levels(), ["acme Saga 0"]);
        assert_eq!(stops(&told, &saga), Vec::<String>::new());
    }
    let listed = ends(48, named(30, 99.0, "Saga"));
    let given_back = ends(7 * 24, seen(numbered(1, 2.0, NUMBER)));
    assert_eq!(world(&[listed, given_back]).levels(), ["acme Saga 2"]);

    // Read before the answer that says that it is full, or with no word on when it began.
    let two = ["acme Saga 0", "acme model-saga-6 99"];
    let before = |other: LimitReading| world(&[full.clone(), other]).levels();
    assert_eq!(before(unused(31, "Saga")), two);
    let of_a_session = LimitReading {
        source: SourceId::new("plugin"),
        ..unused(1, "Saga")
    };
    assert_eq!(before(of_a_session), two);
    let used = LimitReading {
        amount: Amount::share(0.4),
        ..unused(1, "Saga")
    };
    assert_eq!(before(used), ["acme Saga 40", two[1]]);
}

/// It begins with the first request, and then an answer says when it ends.
#[test]
fn a_week_that_nobody_had_used_is_the_one_that_began() {
    let began = ends(7 * 24, seen(numbered(1, 1.0, NUMBER)));
    let told = world(&[unused(60, "Saga"), began]);
    assert_eq!(told.levels(), ["acme Saga 1"]);
}

/// The week of a few models together, which has no name that anybody knows. The windows of an
/// account end at one moment, so its number would pass for the limit of any one of them.
#[test]
fn a_number_of_a_few_models_is_not_the_limit_of_one() {
    let other = |ago, percent, name: &str| LimitReading {
        label: Some(name.into()),
        ..numbered(ago, percent, NUMBER)
    };
    let group = [
        other(9, 98.0, "model-ode-5"),
        seen(numbered(1, 99.0, NUMBER)),
    ];
    let told = world(&[&group[..], &[named(2, 6.0, "Saga")]].concat());
    assert_eq!(told.levels(), ["acme Saga 6", "acme model-saga-6 99"]);
    for name in ["model-ode-5", "model-saga-6"] {
        assert_eq!(stops(&told, &model(name)), ["model-saga-6"], "{name}");
    }
    let all = limits_now(&told.0.store, UtcMs(NOON)).unwrap();
    let group = all.iter().find(|it| it.reading.scope_is_number).unwrap();
    assert!(!group.is_also("week_of_model|Saga|"));
    // Two of one name are the limit of that name.
    let told = world(&[
        other(9, 5.0, "model-saga-5"),
        seen(numbered(1, 7.0, NUMBER)),
        named(2, 6.0, "Saga"),
    ]);
    assert_eq!(told.levels(), ["acme Saga 7"]);
}

/// Other resets alone make no two limits one: each is open, or was read while the other was.
#[test]
fn two_that_end_at_two_times_stay_two() {
    let number = seen(numbered(10, 5.0, NUMBER));
    let two = |other: LimitReading| world(&[number.clone(), other]).levels();
    let apart = ["acme Saga 6", "acme model-saga-6 5"];
    assert_eq!(two(ends(30, named(1, 6.0, "Saga"))), apart);
    assert_eq!(two(ended(2, named(60, 6.0, "Saga"))), apart);
    // Read after the reset of the other, and full: its window began four days ago.
    let full = ends(3 * 24, seen(numbered(1, 99.0, "9a31f0aa")));
    let told = world(&[ended(2, named(60, 72.0, "Saga")), full]);
    assert_eq!(told.levels(), ["acme Saga 72", "acme model-saga-6 99"]);
    assert_eq!(stops(&told, &model("model-saga-6")), ["model-saga-6"]);
    // One began after the other was read, given back early, and by now both have ended.
    let given_back = ends(-1, seen(numbered(60 * 24, 5.0, NUMBER)));
    let old = ends(-24, named(60 * 24 * 8, 6.0, "Saga"));
    assert_eq!(world(&[old, given_back]).levels(), apart);
    // Both ended, and another day.
    let old = ends(-30, seen(numbered(60 * 40, 5.0, NUMBER)));
    let both = world(&[old, ends(-1, named(80, 6.0, "Saga"))]);
    assert_eq!(both.levels(), apart);
}

/// What was said of the window that ended stops nobody in the next one, and is no word on it.
#[test]
fn nothing_of_the_window_before_holds_of_the_next() {
    let saga = model("model-saga-6");
    let full = ended(2, seen(numbered(50, 99.0, NUMBER)));
    // It says neither how much is used nor until when, so it stands for a while.
    let next = after(2, named(1, 0.0, "Saga"));
    let told = world(&[full.clone(), refused(5), next]);
    assert_eq!(told.levels(), ["acme Saga 0"]);
    assert_eq!(stops(&told, &saga), Vec::<String>::new());

    let listed = LimitReading {
        binding: Some(true),
        severity: Some("critical".into()),
        ..ended(2, named(50, 99.0, "Saga"))
    };
    let next = after(2, numbered(1, 0.0, NUMBER));
    let told = world(&[full, listed, next]);
    let all = limits_now(&told.0.store, UtcMs(NOON)).unwrap();
    let words: Vec<_> = all
        .iter()
        .map(|it| (it.reading.binding, it.reading.severity.clone()))
        .collect();
    assert_eq!(words, [(None, None)]);
    assert_eq!(stops(&told, &saga), Vec::<String>::new());
    // One that fills at once stops whom it counts, under its name.
    told.learn([after(2, numbered(0, 99.0, NUMBER)).into()]);
    assert_eq!(stops(&told, &saga), ["Saga"]);
}

/// An answer that says that the server refused, and neither how much is used nor until when.
fn refused(ago: i64) -> LimitReading {
    LimitReading {
        amount: Amount::default(),
        resets: None,
        refusing: Some(true),
        ..numbered(ago, 0.0, NUMBER)
    }
}

/// #899: the last level of the window that ended hid the refusal, and the gate said go while the
/// server refused.
#[test]
fn a_refusal_after_the_reset_is_of_the_next_window() {
    let saga = model("model-saga-6");
    let number = ended(20, seen(numbered(50, 72.0, NUMBER)));
    let name = ended(20, named(60, 72.0, "Saga"));
    let nobody = Vec::<String>::new();
    let after_it = |old: &[&LimitReading], ago: i64| {
        let old = old.iter().map(|it| (*it).clone());
        world(&old.chain([refused(ago)]).collect::<Vec<_>>())
    };
    let one = |told: &World| {
        let windows = told.limits().windows;
        assert_eq!(windows.len(), 1, "{windows:?}");
        (
            windows[0].percent,
            windows[0].resets_in,
            windows[0].is_due(),
        )
    };
    // By its number alone, and under its name, where that is seen or can be no other.
    let unseen = ended(20, numbered(50, 72.0, NUMBER));
    let ways: [(&[&LimitReading], &str); 3] = [
        (&[&number], "model-saga-6"),
        (&[&name, &number], "Saga"),
        (&[&name, &unseen], "Saga"),
    ];
    for (old, label) in ways {
        let told = after_it(old, 14);
        assert_eq!(one(&told), (100.0, None, false));
        assert_eq!(stops(&told, &saga), [label]);
        // For a quarter of an hour, or until a request goes through.
        assert_eq!(stops(&after_it(old, 16), &saga), nobody);
        let went_through = LimitReading {
            refusing: Some(false),
            ..refused(13)
        };
        told.learn([went_through.into()]);
        assert_eq!(stops(&told, &saga), nobody);
    }
    // Listed as nobody has used it yet, which is no word on refusals.
    let told = after_it(&[&name, &number], 14);
    told.learn([unused(1, "Saga").into()]);
    assert_eq!(told.levels(), ["acme Saga 0"]);
    assert_eq!(stops(&told, &saga), ["Saga"]);
}

/// The newer window of the name takes the place of the old one of the number, on which the
/// refusal comes.
#[test]
fn a_refusal_after_a_week_was_given_back_is_of_the_new_one() {
    let saga = model("model-saga-6");
    let full = ends(48, seen(numbered(30, 99.0, NUMBER)));
    let new = 7 * 24;
    for given_back in [after(2, named(2, 0.0, "Saga")), unused(2, "Saga")] {
        let told = |refusal: LimitReading| world(&[full.clone(), given_back.clone(), refusal]);
        let after_it = told(refused(1));
        assert_eq!(after_it.levels(), ["acme Saga 0"]);
        assert_eq!(stops(&after_it, &saga), ["Saga"]);
        let dated = told(after(2, refused(1)));
        assert_eq!(stops(&dated, &saga), ["Saga"]);
        let left = dated.limits().windows[0].resets_in;
        assert_eq!(left, Some(new * 3600 - 120));
        // Of the week that was given back, it is over with that.
        for before in [refused(5), ends(48, refused(5))] {
            assert_eq!(stops(&told(before), &saga), Vec::<String>::new());
        }
    }
}

/// An answer can have a limit under its name or by its number, and the later of the two says
/// whether requests go through.
#[test]
fn the_last_word_on_refusals_counts_by_whichever_name() {
    let saga = model("model-saga-6");
    let said = |refusing: bool, reading: LimitReading| LimitReading {
        refusing: Some(refusing),
        ..reading
    };
    let by_number = |ago, refusing| said(refusing, seen(numbered(ago, 72.0, NUMBER)));
    let by_name = |ago, refusing| said(refusing, named(ago, 72.0, "Saga"));
    let stopped = |both: [LimitReading; 2]| stops(&world(&both), &saga);
    let nobody = Vec::<String>::new();
    assert_eq!(stopped([by_number(5, true), by_name(3, false)]), nobody);
    assert_eq!(stopped([by_name(5, true), by_number(3, false)]), nobody);
    assert_eq!(stopped([by_number(5, false), by_name(3, true)]), ["Saga"]);
    assert_eq!(stopped([by_name(5, false), by_number(3, true)]), ["Saga"]);
}

/// Whom a full one stops, before anybody can name it and after.
#[test]
fn a_full_one_stops_whom_it_counts() {
    let (saga, ode) = (model("model-saga-6"), model("model-ode-5"));
    let who = [&saga, &ode, &Model::Any, &Model::Unclear];
    let stopped = |world: &World| who.map(|model| stops(world, model).len());

    let nobody_knows = world(&[numbered(2, 99.0, NUMBER)]);
    assert_eq!(stopped(&nobody_knows), [0, 0, 1, 0]);
    // Who names no model is stopped by every limit there is (W3).
    nobody_knows.learn([named(9, 60.0, "Saga").into()]);
    assert_eq!(nobody_knows.levels(), ["acme Saga 99"]);
    assert_eq!(stopped(&nobody_knows), [1, 0, 1, 0]);
    // With a second one there, the old level of the first is all that its callers have.
    nobody_knows.learn([named(9, 10.0, "Ode").into()]);
    assert_eq!(stopped(&nobody_knows), [0, 0, 1, 0]);

    // Refused in an answer, and then listed with a level that is under every bar.
    let refused = LimitReading {
        refusing: Some(true),
        ..numbered(5, 97.0, NUMBER)
    };
    let told = world(&[refused, named(2, 97.0, "Saga")]);
    assert_eq!(told.levels(), ["acme Saga 97"]);
    assert_eq!(stopped(&told), [1, 0, 1, 0]);
    // An answer that went through since.
    told.learn([numbered(1, 97.0, NUMBER).into()]);
    assert_eq!(stopped(&told), [0, 0, 0, 0]);
}

/// What somebody said of it under one of its names holds under the other.
#[test]
fn it_goes_by_its_number_and_by_its_name() {
    let is_also = |world: &World, name: &str| {
        let all = limits_now(&world.0.store, UtcMs(NOON)).unwrap();
        let its = |it: &&LimitNow| it.window.account == "acme";
        let its = all.iter().filter(its);
        its.map(|it| it.is_also(name)).collect::<Vec<_>>()
    };
    let (number, name) = (format!("week_of_model|{NUMBER}|"), "week_of_model|Saga|");
    // Nobody has seen which model it is, and it can be no other.
    let told = world(&[numbered(9, 5.0, NUMBER), named(2, 6.0, "Saga")]);
    assert_eq!(is_also(&told, &number), [true]);
    // It was seen once, on whatever account, and now nobody numbers it.
    let seen = LimitReading {
        label: Some("model-saga-5".into()),
        ..ends(-100, of("globex", numbered(60 * 24 * 20, 5.0, NUMBER)))
    };
    let told = world(&[seen.clone(), named(2, 6.0, "Saga"), named(2, 6.0, "Epic")]);
    assert_eq!(is_also(&told, &number), [false, true]);
    assert_eq!(is_also(&told, "week|264d05e766ec|"), [false, false]);
    // Or nobody names it.
    let told = world(&[seen, numbered(2, 6.0, NUMBER)]);
    assert_eq!(is_also(&told, name), [true]);
    for other in [
        "week_of_model|Epic|",
        "week_of_model|5|",
        "week_of_model",
        "week_of_model||Saga",
    ] {
        assert_eq!(is_also(&told, other), [false], "{other}");
    }
}
