//! A switcher that has not answered a limit yet (R4): Pacer read it first, and the
//! switcher is still on that login, neither holding nor with a login to move to.

use super::*;

/// The week of a login resets this many seconds from the start: further off than a
/// wait sleeps.
const WEEK_ENDS: i64 = 320_000;

/// The windows of `account` at `at`: a short one at 40%, its week at `week`%.
fn windows(account: &str, at: i64, week: f64, week_ends: i64) -> Vec<Window> {
    let of = |id: &str, percent: f64, ends: i64| Window {
        account: account.to_owned(),
        ..window(id, percent, Some(ends - at))
    };
    vec![of("5h", 40.0, at + 6_000), of("7d", week, week_ends)]
}

/// What the switcher wrote at `written`.
fn heartbeat(written: i64, active: &str, holding: bool, next_room: Option<i64>) -> Heartbeat {
    Heartbeat {
        updated: after(written),
        active: active.to_owned(),
        holding,
        targets: vec![],
        next_room: next_room.map(after),
        spare: None,
        next_spare: None,
    }
}

/// One that has not answered: it wrote just now, on the full login.
fn unanswered(at: i64) -> Heartbeat {
    heartbeat(at, "acme", false, None)
}

fn look(wait: &mut Wait, at: i64, windows: &[Window], heartbeat: &Heartbeat) -> Step {
    wait.look(&Look {
        now: after(at),
        windows,
        binding: windows,
        runs: None,
        others: &[],
        follows_login: true,
        heartbeat: Some(heartbeat),
        login_ahead: None,
    })
}

fn full(at: i64) -> Vec<Window> {
    windows("acme", at, 99.0, WEEK_ENDS)
}

fn outlook_of(step: &Step) -> Option<Outlook> {
    step.record.as_ref().map(|paused| paused.outlook)
}

/// Looks every minute from `from` to `to`, with one that has not answered all along.
/// Each one holds for it.
fn held_through(wait: &mut Wait, from: i64, to: i64) {
    for at in (from..=to).step_by(60) {
        let step = look(wait, at, &full(at), &unanswered(at));
        assert_eq!(step.end, None, "at {at}");
        assert_eq!(outlook_of(&step), Some(Outlook::Pending), "at {at}");
    }
}

fn not_answered(step: Step) -> TooFar {
    let Some(End::TooFar(far)) = step.end else {
        panic!("{:?}", step.end);
    };
    let why = far.room_ended.map(|ended| ended.why);
    assert_eq!(why, Some(RoomGone::NotAnswered));
    // It holds for it no more, so the file must not say that it does.
    assert_eq!(far.paused.outlook, Outlook::None);
    assert!(!far.no_switch);
    *far
}

#[test]
fn the_gate_says_that_the_switcher_has_not_answered_yet() {
    let full = full(0);
    let outlook_with = |heartbeat: Option<&Heartbeat>, account: &str| {
        let look = Look {
            now: START,
            windows: &full,
            binding: &full,
            runs: None,
            others: &[],
            follows_login: true,
            heartbeat,
            login_ahead: None,
        };
        outlook(&look, account, Some(WEEK_ENDS), RULES.max_wait).0
    };
    assert_eq!(outlook_with(Some(&unanswered(0)), "acme"), Outlook::Pending);
    // A pause that names no login is of every one that is judged.
    assert_eq!(outlook_with(Some(&unanswered(0)), ""), Outlook::Pending);
    // Its only target is the login it is on: nowhere to go, and no answer either.
    let mut itself = unanswered(0);
    itself.targets = vec!["acme".to_owned()];
    assert_eq!(outlook_with(Some(&itself), "acme"), Outlook::Pending);

    // One that holds has answered, and one that stopped answers nothing.
    let holding = heartbeat(0, "acme", true, None);
    assert_eq!(outlook_with(Some(&holding), "acme"), Outlook::None);
    let stale = heartbeat(-600, "acme", false, None);
    assert_eq!(outlook_with(Some(&stale), "acme"), Outlook::None);
    // It is content on another login: the pause of this one is not its to answer.
    let elsewhere = heartbeat(0, "globex", false, None);
    assert_eq!(outlook_with(Some(&elsewhere), "acme"), Outlook::None);
    assert_eq!(outlook_with(None, "acme"), Outlook::None);
}

#[test]
fn a_switch_while_it_is_waited_for_resumes() {
    let mut wait = Wait::new(RULES, None);
    let first = look(&mut wait, 0, &full(0), &unanswered(0));
    assert_eq!(first.end, None);
    assert_eq!(
        first.record.map(|paused| (paused.outlook, paused.note)),
        Some((Outlook::Pending, Note::ForAnswer))
    );
    let [Say::WaitingForAnswer { within, .. }] = first.says[..] else {
        panic!("{:?}", first.says);
    };
    assert_eq!(within, 600);
    held_through(&mut wait, 60, 240);

    // It moved, to a login with room.
    let room = windows("globex", 300, 20.0, WEEK_ENDS);
    let step = look(
        &mut wait,
        300,
        &room,
        &heartbeat(300, "globex", false, None),
    );
    let switched = Resumed::Switched {
        from: "acme".to_owned(),
        to: "globex".to_owned(),
    };
    assert_eq!(step.end, Some(End::Resumed(switched)));
}

#[test]
fn an_answer_with_a_next_room_is_held_for_as_any_other() {
    let mut wait = Wait::new(RULES, None);
    held_through(&mut wait, 0, 120);
    // It holds now, for room in an hour.
    let room = 180 + 3_600;
    let answered = |at| heartbeat(at, "acme", true, Some(room));
    let step = look(&mut wait, 180, &full(180), &answered(180));
    assert!(matches!(step.says[..], [Say::WaitingForRoom { .. }]));
    // Long past the while an answer was waited for.
    for at in (240..=room).step_by(60) {
        let step = look(&mut wait, at, &full(at), &answered(at));
        assert_eq!(step.end, None, "at {at}");
        let record = step.record.map(|paused| (paused.outlook, paused.note));
        let next_room = Note::ForNextRoom(after(room));
        assert_eq!(record, Some((Outlook::Later, next_room)), "at {at}");
    }
}

#[test]
fn no_answer_in_ten_minutes_is_the_end_of_the_wait() {
    let mut wait = Wait::new(RULES, None);
    held_through(&mut wait, 0, 540);
    let far = not_answered(look(&mut wait, 600, &full(600), &unanswered(600)));
    assert_eq!(far.paused.left, Some(WEEK_ENDS - 600));
}

#[test]
fn a_sleep_does_not_start_the_ten_minutes_again() {
    // Asleep for longer than all of it: over at once.
    let mut wait = Wait::new(RULES, None);
    held_through(&mut wait, 0, 60);
    not_answered(look(&mut wait, 3_660, &full(3_660), &unanswered(3_660)));

    // Asleep for a part of it, and the switcher has not written since: its last word
    // stands for a few minutes, as for a switch, but the ten minutes go on from the first.
    let mut wait = Wait::new(RULES, None);
    held_through(&mut wait, 0, 60);
    let step = look(&mut wait, 400, &full(400), &unanswered(60));
    assert_eq!(outlook_of(&step), Some(Outlook::Pending));
    held_through(&mut wait, 460, 580);
    not_answered(look(&mut wait, 640, &full(640), &unanswered(640)));
}

#[test]
fn a_switcher_that_stops_while_it_is_waited_for_has_stopped() {
    let mut wait = Wait::new(RULES, None);
    held_through(&mut wait, 0, 60);
    // It went quiet after that. Its word is fresh for three minutes, and a wait that
    // holds for it tolerates three more.
    for at in (120..=420).step_by(60) {
        let step = look(&mut wait, at, &full(at), &unanswered(60));
        assert_eq!(outlook_of(&step), Some(Outlook::Pending), "at {at}");
    }
    let step = look(&mut wait, 480, &full(480), &unanswered(60));
    let Some(End::TooFar(far)) = step.end else {
        panic!("{:?}", step.end);
    };
    let why = far.room_ended.map(|ended| ended.why);
    assert_eq!(why, Some(RoomGone::SwitcherStopped));
}

#[test]
fn a_stale_heartbeat_is_no_switcher_that_could_answer() {
    let mut wait = Wait::new(RULES, None);
    let step = look(
        &mut wait,
        0,
        &full(0),
        &heartbeat(-600, "acme", false, None),
    );
    let Some(End::TooFar(far)) = step.end else {
        panic!("{:?}", step.end);
    };
    assert_eq!(far.room_ended, None);
    assert_eq!(far.paused.outlook, Outlook::None);
}

#[test]
fn a_switcher_that_is_content_elsewhere_changes_nothing() {
    // No pause: room at once, whatever it says.
    let mut wait = Wait::new(RULES, None);
    let room = windows("acme", 0, 30.0, WEEK_ENDS);
    let step = look(&mut wait, 0, &room, &unanswered(0));
    assert_eq!(step.end, Some(End::Room));

    // The pause is of one login, and the switcher is content on another that is judged
    // too: it has nothing to answer for this one.
    let mut wait = Wait::new(RULES, None);
    let mut both = windows("acme", 0, 30.0, WEEK_ENDS);
    both.extend(windows("globex", 0, 99.0, WEEK_ENDS));
    let content = heartbeat(0, "acme", false, None);
    let step = look(&mut wait, 0, &both, &content);
    let Some(End::TooFar(far)) = step.end else {
        panic!("{:?}", step.end);
    };
    assert_eq!(far.stop.account, "globex");
    assert_eq!(far.room_ended, None);
}

#[test]
fn a_near_reset_is_held_to_and_the_record_says_so_only_for_a_while() {
    let mut wait = Wait::new(RULES, None);
    let near = |at: i64| windows("acme", at, 99.0, 1_200);
    for at in (0..1_200).step_by(60) {
        let step = look(&mut wait, at, &near(at), &unanswered(at));
        assert_eq!(step.end, None, "at {at}");
        let outlook = if at < 600 {
            Outlook::Pending
        } else {
            Outlook::None
        };
        assert_eq!(outlook_of(&step), Some(outlook), "at {at}");
    }
    let reset = windows("acme", 1_200, 0.0, 1_200 + 604_800);
    let step = look(&mut wait, 1_200, &reset, &unanswered(1_200));
    let reset = Resumed::Reset {
        label: "7d".to_owned(),
    };
    assert_eq!(step.end, Some(End::Resumed(reset)));
}
