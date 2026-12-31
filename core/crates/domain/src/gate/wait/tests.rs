mod answer;
mod aside;
mod model;

use proptest::prelude::*;

use super::super::judge_logins;
use super::super::verdict::tests::window;
use super::*;

const START: UtcMs = UtcMs(1_768_381_200_000);

/// One window as it goes on by itself: it keeps its level until it resets, and is
/// empty after that.
#[derive(Debug, Clone)]
struct Level {
    account: usize,
    percent: f64,
    /// Seconds from the start.
    resets: Option<i64>,
    refusing: bool,
}

#[derive(Debug, Clone)]
struct World {
    levels: Vec<Level>,
    /// When the work moves from the first login to the second.
    moves: Option<i64>,
    /// From when to when nobody answers, and how.
    silence: Option<(i64, i64, Unread)>,
    /// What the switcher says of itself, with its next room in seconds from the start.
    switcher: Option<(bool, bool, Option<i64>)>,
}

const LOGINS: [&str; 2] = ["acme", "globex"];

impl World {
    fn windows(&self, login: usize, at: i64) -> Vec<Window> {
        let of = self.levels.iter().enumerate();
        let of = of.filter(|(_, level)| level.account == login);
        of.map(|(nth, level)| {
            let left = level.resets.map(|resets| resets - at);
            let over = left.is_some_and(|left| left <= 0);
            Window {
                account: LOGINS[login].to_owned(),
                refusing: level.refusing && !over,
                half_hour: Some(0.0),
                ..window(
                    &format!("w{nth}"),
                    if over { 0.0 } else { level.percent },
                    if over { None } else { left },
                )
            }
        })
        .collect()
    }

    fn heartbeat(&self, at: i64) -> Option<Heartbeat> {
        let (holding, has_target, room) = self.switcher?;
        Some(Heartbeat {
            updated: after(at),
            active: LOGINS[0].to_owned(),
            holding,
            targets: has_target
                .then(|| "initech".to_owned())
                .into_iter()
                .collect(),
            next_room: room.map(after),
            spare: None,
            next_spare: None,
        })
    }
}

fn after(seconds: i64) -> UtcMs {
    UtcMs(START.0 + seconds * SECOND_MS)
}

const RULES: WaitRules = WaitRules {
    bar: Bar {
        cap: None,
        margin: 0,
    },
    headroom: None,
    interval: 60,
    max_wait: 21_600,
    max_age: 900,
    switch_grace: 600,
    armed: false,
};

struct Ended {
    at: i64,
    end: End,
    says: Vec<Say>,
    /// What was true at the last look that was answered, and when that was.
    windows: Vec<Window>,
    answered: i64,
}

/// The same wait in the next build of this program, from what the one before wrote down.
fn goes_on(wait: &Wait, rules: WaitRules) -> Wait {
    let written = serde_json::to_string(wait).unwrap();
    let read: Wait = serde_json::from_str(&written).unwrap();
    read.going_by(rules)
}

/// Runs a wait to its end. Before each look it goes on as another build, which knows all that it
/// knew.
fn wait(world: &World, rules: WaitRules) -> Ended {
    let mut wait = Wait::new(rules, None);
    let (mut at, mut says, mut windows, mut answered) = (0, vec![], vec![], 0);
    loop {
        let next = goes_on(&wait, rules);
        assert_eq!(next, wait);
        wait = next;
        let silent = world
            .silence
            .filter(|(from, to, _)| (*from..*to).contains(&at));
        let login = usize::from(world.moves.is_some_and(|moves| at >= moves));
        let now = world.windows(login, at);
        let nothing = now.is_empty().then_some(Unread::Empty);
        let step = if let Some(how) = silent.map(|(_, _, how)| how).or(nothing) {
            wait.unread(after(at), how)
        } else {
            windows = now;
            answered = at;
            let others = world.windows(1 - login, at);
            let others = judge_logins(&others, &BTreeMap::new(), None);
            let heartbeat = world.heartbeat(at);
            wait.look(&Look {
                now: after(at),
                windows: &windows,
                binding: &windows,
                others: &others,
                follows_login: true,
                heartbeat: heartbeat.as_ref(),
                login_ahead: None,
            })
        };
        says.extend(step.says);
        // What it sleeps to is never further off than that, whatever comes after.
        match step
            .record
            .as_ref()
            .map(|paused| (&paused.note, paused.left))
        {
            Some((Note::ForReset | Note::ForRoom, Some(left))) => assert!(left <= rules.max_wait),
            Some((Note::ForSooner { left, .. }, _)) => assert!(*left <= Some(rules.max_wait)),
            _ => {}
        }
        if let Some(end) = step.end {
            return Ended {
                at,
                end,
                says,
                windows,
                answered,
            };
        }
        at += rules.interval;
        assert!(at < 30 * 86_400, "it never ends");
    }
}

prop_compose! {
    fn any_level()(
        account in 0usize..2,
        percent in prop_oneof![90.0f64..105.0, 0.0f64..100.0],
        resets in prop::option::weighted(0.9, prop_oneof![1i64..21_600, 1i64..600_000]),
        refusing in prop::bool::weighted(0.1),
    ) -> Level {
        Level { account, percent, resets, refusing }
    }
}

fn any_silence() -> impl Strategy<Value = (i64, i64, Unread)> {
    let how = prop::sample::select(vec![
        Unread::Silent,
        Unread::Empty,
        Unread::Refused,
        Unread::BadToken,
    ]);
    (0i64..30_000, 1i64..30_000, how).prop_map(|(from, long, how)| (from, from + long, how))
}

prop_compose! {
    fn any_world(switcher: bool)(
        levels in prop::collection::vec(any_level(), 1..5),
        moves in prop::option::of(0i64..30_000),
        silence in prop::option::of(any_silence()),
        says in any::<(bool, bool)>(),
        room in prop::option::of(-600i64..700_000),
    ) -> World {
        World {
            levels,
            moves,
            silence,
            switcher: switcher.then_some((says.0, says.1, room)),
        }
    }
}

/// Nothing that ends a wait may leave its reader to find out that a window is full.
fn check_end(ended: &Ended) -> Result<(), TestCaseError> {
    let was_full = full(&ended.windows, RULES.bar);
    match &ended.end {
        End::Room | End::Resumed(_) => prop_assert!(was_full.is_empty()),
        End::Unconfirmed(stop) => {
            let window = ended.windows.iter().find(|window| window.id == stop.id);
            prop_assert!(window.is_some());
            // Never in silence while a window that was full at the last answer may
            // still be: each of them has had its reset by now (T6).
            for stop in &was_full {
                let due = stop.resets_in.map(|left| ended.answered + left);
                prop_assert!(due.is_some_and(|due| due <= ended.at), "{stop:?}");
            }
        }
        End::TooFar(far) => {
            let left = far.paused.left;
            prop_assert!(left.is_none_or(|left| left > RULES.max_wait));
        }
        End::Unread(_) => {}
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn a_wait_ends_with_room_or_says_why_not(world in any_world(false)) {
        let ended = wait(&world, RULES);
        check_end(&ended)?;
        // Each window may be one more pause when the one before it is over, and the time
        // without an answer comes on top.
        let pauses = world.levels.len() as i64 + 1;
        let longest = pauses * (RULES.max_wait + RULES.interval) + 60_000 + RULES.max_age;
        prop_assert!(ended.at <= longest, "{} s", ended.at);
    }

    /// For one limit and with somebody who answers, `--max-wait` is the longest there is.
    #[test]
    fn a_wait_for_one_limit_is_never_longer_than_max_wait(mut world in any_world(false)) {
        world.levels.truncate(1);
        world.levels[0].account = 0;
        world.moves = None;
        world.silence = None;
        let ended = wait(&world, RULES);
        check_end(&ended)?;
        prop_assert!(ended.at <= RULES.max_wait + RULES.interval, "{} s", ended.at);
        if matches!(ended.end, End::Room) {
            prop_assert_eq!(ended.at, 0);
            prop_assert!(ended.says.is_empty());
        }
    }

    /// A switcher can make it longer, whatever it says of itself, but not for ever.
    #[test]
    fn a_switcher_holds_a_wait_to_its_word(mut world in any_world(true)) {
        world.moves = None;
        let ended = wait(&world, WaitRules { interval: 300, ..RULES });
        check_end(&ended)?;
        let room = world.switcher.and_then(|(_, _, room)| room).unwrap_or(0).max(0);
        let held = room.min(7 * 86_400) + 600 + 180;
        let pauses = world.levels.len() as i64 + 1;
        let one = held.max(RULES.max_wait) + RULES.switch_grace + 600;
        let longest = pauses * one + 60_000 + RULES.max_age;
        prop_assert!(ended.at <= longest, "{} s", ended.at);
    }
}

fn level(percent: f64, resets: i64) -> Level {
    Level {
        account: 0,
        percent,
        resets: Some(resets),
        refusing: false,
    }
}

fn world(levels: Vec<Level>) -> World {
    World {
        levels,
        moves: None,
        silence: None,
        switcher: None,
    }
}

#[test]
fn a_refusal_is_waited_out_and_its_end_is_told() {
    let mut refused = level(60.0, 3000);
    refused.refusing = true;
    let ended = wait(&world(vec![refused]), RULES);
    let label = "w0".to_owned();
    assert_eq!(ended.end, End::Resumed(Resumed::Reset { label }));
    assert_eq!(ended.at, 3000);

    // A newer answer that went through ends it sooner.
    let pause = |refusing| Window {
        refusing,
        ..window("w0", 60.0, Some(3000))
    };
    let mut wait = Wait::new(RULES, None);
    let mut look = |at, windows: &[Window]| {
        wait.look(&Look {
            now: after(at),
            windows,
            binding: windows,
            others: &[],
            follows_login: true,
            heartbeat: None,
            login_ahead: None,
        })
    };
    assert_eq!(look(0, &[pause(true)]).end, None);
    let end = look(60, &[pause(false)]).end;
    let accepted = Resumed::Accepted {
        label: "w0".to_owned(),
        percent: Some(60.0),
    };
    assert_eq!(end, Some(End::Resumed(accepted)));
}

/// A refusal that says neither a level nor until when is all that is known of its window, and is
/// over after a while (#899): then nobody tells of the window any more. The gate says go, and a
/// wait held on for as long as it may.
#[test]
fn a_refusal_that_nobody_tells_of_any_more_is_over() {
    let refused = Window {
        refusing: true,
        ..window("w0", 100.0, None)
    };
    let other = window("w1", 10.0, Some(9000));
    // What the wait finds after a quarter of an hour in which it was refused.
    let then = |pause: &Window, windows: &[Window]| {
        let mut wait = Wait::new(RULES, None);
        let mut look = |at, windows: &[Window]| {
            let look = Look {
                now: after(at),
                windows,
                binding: windows,
                others: &[],
                follows_login: true,
                heartbeat: None,
                login_ahead: None,
            };
            wait.look(&look).end
        };
        assert_eq!(look(0, &[pause.clone(), other.clone()]), None);
        look(900, windows)
    };
    let label = "w0".to_owned();
    let over = Some(End::Resumed(Resumed::Reset { label }));
    assert_eq!(then(&refused, std::slice::from_ref(&other)), over);
    // One that said when it resets is held until then, and so is one of a login that nobody says
    // anything of.
    let dated = window("w0", 100.0, Some(3000));
    assert_eq!(then(&dated, std::slice::from_ref(&other)), None);
    assert_eq!(then(&refused, &[]), None);
}

#[test]
fn a_limit_that_never_says_when_it_resets_is_given_up_on() {
    let mut never = level(100.0, 0);
    never.resets = None;
    let ended = wait(&world(vec![never]), RULES);
    let End::TooFar(far) = ended.end else {
        panic!("{:?}", ended.end);
    };
    assert_eq!(far.paused.left, None);
    assert_eq!(ended.at, RULES.max_wait);
}

#[test]
fn silence_does_not_resume_while_another_window_may_still_be_full() {
    // One window resets at 3600 s; the other was full too and never said when.
    let mut undated = level(99.0, 0);
    undated.resets = None;
    let mut silent = world(vec![level(99.0, 3600), undated]);
    silent.silence = Some((120, 100_000, Unread::Silent));
    let ended = wait(&silent, RULES);
    assert_eq!(ended.end, End::Unread(Unread::Silent));
    // Held to the first reset, then `max_age` for the one with none.
    assert!(ended.at >= 3600 + RULES.max_age, "{} s", ended.at);
}

/// A wait that took a pause on (`answered_before`) and never had an answer of its own does not
/// know what else was full: at the reset in silence that is no room, but a miss as any other,
/// held for `max_age` and then given up on (T4, T6). One that had looked knows: nothing else was
/// full, and the reset is a resume.
#[test]
fn silence_at_the_reset_resumes_only_a_wait_that_knows_what_else_was_full() {
    let five = Stop {
        account: "acme".to_owned(),
        ..full(&[window("w0", 99.0, Some(3600))], RULES.bar)[0].clone()
    };
    let held = || Some(Anchor::new(five.clone(), START));
    let silent_until = |wait: &mut Wait, from: i64| {
        let mut at = from;
        loop {
            let step = wait.unread(after(at), Unread::Silent);
            if let Some(end) = step.end {
                return (at, end, step.says);
            }
            at += RULES.interval;
            assert!(at < 86_400, "it never ends");
        }
    };

    let mut taken_on = Wait::new(RULES, held());
    taken_on.answered_before();
    let (at, end, _) = silent_until(&mut taken_on, 60);
    assert_eq!(end, End::Unread(Unread::Silent));
    // The first miss is at the reset.
    assert_eq!(at, 3600 + RULES.max_age - RULES.interval);

    let mut looked = Wait::new(RULES, held());
    let mut windows = vec![window("w0", 99.0, Some(3600))];
    windows[0].account = "acme".to_owned();
    let step = looked.look(&Look {
        now: START,
        windows: &windows,
        binding: &windows,
        others: &[],
        follows_login: true,
        heartbeat: None,
        login_ahead: None,
    });
    assert_eq!(step.end, None);
    let (at, end, _) = silent_until(&mut looked, 60);
    assert_eq!(end, End::Unconfirmed(five.clone()));
    assert_eq!(at, 3600);
}

/// More room than none is asked of the login that work moved to only where that resets within six
/// hours (A2): whatever `--max-wait`, and not where nobody says when. Points that were given are
/// asked for always, and no login that is full has room. A window that has ended asks for none.
#[test]
fn a_switch_asks_for_points_only_where_the_reset_is_near() {
    let cases = [
        (97.0, Some(1), None, false),
        (97.0, Some(21_600), None, false),
        (97.0, Some(21_601), None, true),
        (97.0, Some(500_000), None, true),
        (97.0, None, None, true),
        (93.0, Some(21_600), None, true),
        (98.0, Some(21_601), None, false),
        (98.0, None, None, false),
        (97.0, Some(500_000), Some(2), false),
        (97.0, None, Some(2), false),
        (97.0, Some(500_000), Some(1), true),
        (97.0, Some(1), Some(0), true),
        (98.0, Some(500_000), Some(0), false),
        (97.0, Some(0), None, true),
        (97.0, Some(-7_200), None, true),
        (97.0, Some(-7_200), Some(5), true),
    ];
    for (percent, resets_in, headroom, goes) in cases {
        for max_wait in [3_600, 21_600, 700_000] {
            let rules = WaitRules {
                headroom,
                max_wait,
                ..RULES
            };
            let on = |account: &str, percent, resets_in| Window {
                account: account.to_owned(),
                ..window("w0", percent, resets_in)
            };
            let mut wait = Wait::new(rules, None);
            let mut look = |at, windows: &[Window]| {
                wait.look(&Look {
                    now: after(at),
                    windows,
                    binding: windows,
                    others: &[],
                    follows_login: true,
                    heartbeat: None,
                    login_ahead: None,
                })
            };
            assert_eq!(look(0, &[on("acme", 99.0, Some(3_000))]).end, None);
            let end = look(60, &[on("globex", percent, resets_in)]).end;
            let switched = Resumed::Switched {
                from: "acme".to_owned(),
                to: "globex".to_owned(),
            };
            let case = format!("{percent} {resets_in:?} {headroom:?} {max_wait}");
            assert_eq!(end == Some(End::Resumed(switched)), goes, "{case}: {end:?}");
        }
    }
}
