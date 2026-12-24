//! The cases of the Mac's `OAuthPollSchedulerTests`, `SchedulerExternalPollTests` and
//! `LaneStaggerTests`, and whole days of both.

use super::*;

const NOW: i64 = 1_797_595_200_000;
const S: i64 = 1000;

fn at(seconds: i64) -> Option<UtcMs> {
    Some(UtcMs(NOW + seconds * S))
}

fn asked(seconds: i64) -> Lane {
    Lane {
        asked: at(seconds),
        ..Lane::default()
    }
}

/// `last` and `next` of the other program's questions, and its last answer.
fn shared(own: Option<UtcMs>, last: Option<UtcMs>, next: Option<UtcMs>, ok: Option<UtcMs>) -> Lane {
    Lane {
        asked: own,
        cooling: None,
        other: Some(Other {
            asked: last,
            answered: ok,
            next,
        }),
    }
}

fn active(lanes: &[Lane], now: i64) -> Decision {
    let now = UtcMs(NOW + now * S);
    decide(lanes, turns(lanes, now), now)
}

fn wait(seconds: i64) -> Decision {
    Decision::Wait(UtcMs(NOW + seconds * S))
}

#[test]
fn one_token_is_asked_with_every_five_minutes() {
    assert_eq!(active(&[Lane::default()], 0), Decision::Ask(0));
    assert_eq!(active(&[asked(0)], 0), wait(300));
    assert_eq!(active(&[asked(0)], 299), wait(300));
    assert_eq!(active(&[asked(0)], 300), Decision::Ask(0));
}

#[test]
fn several_tokens_take_turns() {
    let never = Lane::default();
    assert_eq!(active(&[asked(0), never], 0), wait(150));
    assert_eq!(active(&[asked(0), never], 150), Decision::Ask(1));
    assert_eq!(active(&[asked(0), asked(150)], 150), wait(300));
    assert_eq!(active(&[asked(0), asked(150)], 300), Decision::Ask(0));
    assert_eq!(active(&[asked(0), never, never, never, never], 0), wait(60));
    // Each of them had its turn lately.
    assert_eq!(active(&[asked(100), asked(50)], 150), wait(350));
    // A refused one waits alone.
    let refused = Lane {
        cooling: at(400),
        ..asked(0)
    };
    assert_eq!(active(&[refused, never], 150), Decision::Ask(1));
    assert_eq!(active(&[refused], 350), wait(400));
}

#[test]
fn the_other_programs_questions_count() {
    // It asks much later, or just asked, or asks soon.
    assert_eq!(
        active(&[shared(at(-300), None, at(900), None)], 0),
        Decision::Ask(0)
    );
    let just = shared(at(-301), at(-30), None, at(-30));
    assert_eq!(active(&[just], 0), wait(270));
    let soon = shared(at(-300), None, at(60), None);
    assert_eq!(active(&[soon], 0), wait(360));
    // It is late, as it is refused: it needs the room.
    for late in [-60, -1400] {
        let late = shared(at(-300), None, at(late), None);
        assert_eq!(active(&[late], 0), wait(300));
    }
    // Ready long ago and held back since: what counts is when we would really ask.
    let held = shared(at(-400), None, at(200), None);
    assert_eq!(active(&[held], 0), wait(500));
    assert_eq!(
        active(&[shared(at(-400), None, at(400), None)], 0),
        Decision::Ask(0)
    );
}

#[test]
fn nobody_is_kept_waiting_for_ever() {
    let overdue = Decision::Ask(0);
    // It asks all the time and is never answered.
    assert_eq!(
        active(&[shared(at(-901), at(-301), at(-60), None)], 0),
        overdue
    );
    assert_eq!(
        active(&[shared(None, at(-301), at(-60), at(-901))], 0),
        overdue
    );
    // It is answered: then its answers are as good as ours.
    let served = shared(at(-2700), at(-170), at(38), at(-170));
    assert_eq!(active(&[served], 0), wait(338));
    // It asked a moment ago: not right behind it, and that only once.
    let behind = shared(at(-901), at(-68), at(-60), None);
    assert_eq!(active(&[behind], 0), wait(232));
    let refused = Lane {
        cooling: at(600),
        ..shared(at(-901), at(-30), at(-60), None)
    };
    assert_eq!(active(&[refused], 0), wait(600));
}

#[test]
fn each_refusal_makes_the_wait_longer_up_to_an_hour() {
    let minutes = |times, forbidden, asked_to| {
        (cooldown(UtcMs(NOW), times, forbidden, asked_to).0 - NOW) / MINUTE
    };
    let waits: Vec<_> = (1..=6).map(|times| minutes(times, false, None)).collect();
    assert_eq!(waits, [5, 10, 20, 40, 60, 60]);
    assert_eq!(minutes(u32::MAX, false, None), 60);
    assert_eq!(minutes(u32::MAX, true, None), 360);
    assert_eq!(minutes(1, false, Some(30 * MINUTE)), 30);
    assert_eq!(minutes(1, false, Some(i64::MAX / 2)), 60);
    assert_eq!(minutes(1, false, Some(0)), 5);
}

#[test]
fn what_a_wrong_clock_wrote_is_as_if_it_had_been_just_now() {
    let now = UtcMs(NOW);
    let right = |asked, cooling| set_right(at(asked), at(cooling), 2, now);
    let day = 86_400;
    assert_eq!(right(-60, 540), (at(-60), at(540)));
    assert_eq!(right(day, day + 600), (at(0), at(600)));
    // The clock was set after the question.
    assert_eq!(right(-60, day), (at(-60), at(600)));
    assert_eq!(right(day, day + day), (at(0), at(600)));
    assert_eq!(set_right(None, None, 0, now), (None, None));
    let wild = Some(UtcMs(i64::MAX));
    assert_eq!(set_right(wild, wild, 0, now), (at(0), at(0)));

    let other = |asked, answered, next| Other {
        asked: at(asked),
        answered: at(answered),
        next: at(next),
    };
    let right = |it: Other| it.set_right(now);
    assert_eq!(right(other(-60, -60, 540)), other(-60, -60, 540));
    assert_eq!(right(other(day, day - 60, day + 600)), other(0, 0, 600));
    assert_eq!(right(other(-60, -60, 9 * day)), other(-60, -60, day));
    assert_eq!(right(Other::default()), Other::default());
}

/// A person's account with a few tokens, some of which a switcher asks with too.
struct Day {
    lanes: Vec<Lane>,
    /// Every question with a token, ours and the other's.
    questions: Vec<Vec<i64>>,
    ours: Vec<i64>,
    /// How many more times in a row each is refused.
    refusals: Vec<u32>,
    times: Vec<u32>,
}

impl Day {
    fn new(tokens: usize) -> Self {
        Self {
            lanes: vec![Lane::default(); tokens],
            questions: vec![vec![]; tokens],
            ours: vec![],
            refusals: vec![0; tokens],
            times: vec![0; tokens],
        }
    }

    /// Looks every five seconds, as the daemon does, but not while `asleep`.
    fn run(
        &mut self,
        hours: i64,
        asleep: impl Fn(i64) -> bool,
        mut other: impl FnMut(&mut Self, i64),
    ) {
        for second in (0..hours * 3600).step_by(5) {
            if asleep(second) {
                continue;
            }
            other(self, second);
            if let Decision::Ask(nth) = active(&self.lanes, second) {
                self.ask(nth, second);
            }
        }
    }

    fn ask(&mut self, nth: usize, second: i64) {
        self.questions[nth].push(second);
        self.ours.push(second);
        self.lanes[nth].asked = at(second);
        let refused = self.refusals[nth] > 0;
        self.refusals[nth] = self.refusals[nth].saturating_sub(1);
        self.times[nth] = if refused { self.times[nth] + 1 } else { 0 };
        let now = UtcMs(NOW + second * S);
        let cooling = refused.then(|| cooldown(now, self.times[nth], false, Some(0)));
        self.lanes[nth].cooling = cooling;
    }

    fn shortest(&self) -> i64 {
        let of = |questions: &Vec<i64>| {
            let mut questions = questions.clone();
            questions.sort_unstable();
            questions.windows(2).map(|two| two[1] - two[0]).min()
        };
        self.questions
            .iter()
            .filter_map(of)
            .min()
            .unwrap_or(i64::MAX)
    }

    fn gaps(&self) -> Vec<i64> {
        self.ours.windows(2).map(|two| two[1] - two[0]).collect()
    }
}

const NOBODY: fn(&mut Day, i64) = |_, _| {};

#[test]
fn days_of_one_token_and_of_several() {
    for tokens in [1, 2, 3, 7] {
        let mut day = Day::new(tokens);
        day.run(48, |_| false, NOBODY);
        assert!(day.shortest() >= 300, "{tokens}: {}", day.shortest());
        let turn = 300 / tokens as i64;
        let gaps = day.gaps();
        assert!(gaps.iter().all(|gap| (turn..turn + 10).contains(gap)));
    }
}

#[test]
fn tokens_that_came_due_together_are_spread_out_at_once() {
    // As the Mac's did (#350): eight of one account, all asked within forty seconds.
    let mut day = Day::new(8);
    for (nth, lane) in (0..).zip(&mut day.lanes) {
        lane.asked = at(-300 + 5 * nth);
    }
    day.run(2, |_| false, NOBODY);
    assert!(day.shortest() >= 300, "{}", day.shortest());
    let turn = 300 / 8;
    let gaps = day.gaps();
    assert!(
        gaps.iter().all(|gap| (turn..turn + 10).contains(gap)),
        "{gaps:?}"
    );
    // Each has its turn as often: with a look every five seconds, every forty.
    let counts: Vec<_> = day.questions.iter().map(Vec::len).collect();
    assert!(
        counts.iter().all(|count| (22..=23).contains(count)),
        "{counts:?}"
    );
}

#[test]
fn a_laptop_that_sleeps_asks_once_when_it_wakes() {
    let mut day = Day::new(1);
    // Open ten minutes of every hour.
    day.run(72, |second| second % 3600 >= 600, NOBODY);
    assert!(day.shortest() >= 300);
    assert_eq!(day.ours.len(), 72 * 2);
}

#[test]
fn a_storm_of_refusals_is_waited_out_and_the_others_go_on() {
    let mut day = Day::new(3);
    day.refusals = vec![0, 8, 0];
    day.run(24, |_| false, NOBODY);
    assert!(day.shortest() >= 300);
    // 5 + 10 + 20 + 40 + 4 times 60 minutes, and then every five.
    let waited: Vec<_> = day.questions[1]
        .windows(2)
        .map(|two| two[1] - two[0])
        .collect();
    let refused: Vec<_> = waited.iter().take(8).map(|gap| gap / 60).collect();
    assert!(
        refused
            .iter()
            .zip([5, 10, 20, 40, 60, 60, 60, 60])
            .all(|(a, b)| *a >= b && *a < b + 6)
    );
    assert!(waited[8..].iter().all(|gap| *gap < 330));
    // Meanwhile the two others shared the time between them.
    assert!(day.gaps().iter().all(|gap| *gap <= 300));
}

#[test]
fn a_switcher_with_the_same_token_keeps_its_room() {
    // One that works: it says when it asks next, and does.
    let mut day = Day::new(2);
    day.lanes[0].other = Some(Other {
        asked: at(-470),
        answered: at(-470),
        next: at(130),
    });
    day.run(
        24,
        |_| false,
        |day, second| {
            if second % 600 == 130 {
                day.questions[0].push(second);
                day.lanes[0].other = Some(Other {
                    asked: at(second),
                    answered: at(second),
                    next: at(second + 600),
                });
            }
        },
    );
    assert!(day.shortest() >= 300, "{}", day.shortest());
    assert!(day.questions[1].len() > 24 * 11);

    // One that asks every minute and is never answered: we get our turn all the same.
    let mut day = Day::new(1);
    day.run(
        24,
        |_| false,
        |day, second| {
            if second % 60 == 0 {
                day.lanes[0].other = Some(Other {
                    asked: at(second),
                    answered: None,
                    next: at(second + 60),
                });
            }
        },
    );
    assert!(day.ours.len() >= 24, "{}", day.ours.len());
    assert!(day.gaps().iter().all(|gap| *gap >= 900));
}
