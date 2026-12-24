use proptest::prelude::*;

use super::super::{Counts, Level, Live, Login, Model, State, headroom, judge_logins};
use super::*;

pub(in crate::gate) fn window(id: &str, percent: f64, resets_in: Option<i64>) -> Window {
    Window {
        account: "acme".to_owned(),
        id: id.to_owned(),
        label: id.to_owned(),
        counts: Counts::Everything,
        percent,
        low_by: 0.0,
        refusing: false,
        resets_in,
        length_ms: 5 * 3_600_000,
        half_hour: None,
        ten_minutes: None,
        read_ago: Some(60),
        read_every: 300,
        read_for: None,
        live: None,
    }
}

const SAFE: Bar = Bar {
    cap: None,
    margin: 0,
};

#[test]
fn a_refusal_counts_for_more_than_a_percentage() {
    let mut refusing = window("short", 91.0, Some(900));
    assert_eq!(pause(std::slice::from_ref(&refusing), SAFE), None);
    refusing.refusing = true;
    // Whatever the caller would allow: the next request fails.
    for cap in [None, Some(100.0)] {
        let bar = Bar { cap, margin: 0 };
        let stop = pause(std::slice::from_ref(&refusing), bar).unwrap();
        assert_eq!(stop.why, Why::Refused);
    }
    refusing.resets_in = Some(0);
    assert_eq!(pause(&[refusing], SAFE), None);
}

#[test]
fn what_a_reading_may_lack_is_taken_off_the_limit() {
    let mut window = window("short", 50.0, Some(900));
    let mut limits = |burn: Option<f64>| {
        window.half_hour = burn;
        let mut limit = |low_by| {
            window.low_by = low_by;
            window.safe_limit()
        };
        (limit(0.0), limit(1.0))
    };
    // The single point there always is covers it, and so do the two without a burn.
    assert_eq!(limits(Some(0.0)), (99, 99));
    assert_eq!(limits(None), (98, 98));
    assert_eq!(limits(Some(45.0)), (95, 94));
}

#[test]
fn readings_that_follow_each_other_closely_need_less_margin() {
    let mut window = window("short", 50.0, Some(900));
    window.half_hour = Some(60.0);
    window.read_ago = Some(0);
    assert_eq!(window.safe_limit(), 95);
    window.read_every = 60;
    assert_eq!(window.safe_limit(), 99);
}

/// L5, by hand: the estimate's own error by the burn, a point more on rates that are not the
/// login's own, and the climb past its first minute.
#[test]
fn a_live_estimate_is_padded_by_its_own_error() {
    let limit = |burn: f64, basis: Option<&str>, age: i64| {
        let mut window = Window {
            half_hour: Some(burn),
            read_ago: Some(120),
            ..window("short", 40.0, Some(6000))
        };
        let live = Live {
            reading: 40.0,
            estimate: Some(41.5),
            basis: basis.map(str::to_owned),
            age,
        };
        window.judge_live(live, 41.0);
        assert_eq!(window.percent, 41.0);
        window.safe_limit()
    };
    let own = Some("own");
    let edges = [(19.9, 99), (20.0, 98), (39.9, 98), (40.0, 97), (59.9, 97)];
    for (burn, safe) in edges {
        assert_eq!(limit(burn, own, 5), safe, "{burn}%/h");
        // Taken at its word.
        assert_eq!(limit(burn, None, 5), safe, "{burn}%/h");
        assert_eq!(limit(burn, Some("tier"), 5), safe - 1, "{burn}%/h");
    }
    // Four minutes of the burn from 60%/h, and on borrowed rates never past the reading's rule:
    // 60 × (120 + 300) s = 7 points.
    assert_eq!(limit(60.0, own, 5), 96);
    assert_eq!(limit(75.0, own, 5), 95);
    assert_eq!(limit(60.0, Some("tier"), 5), 93);
    // A minute old is allowed for; 90 s more at 40%/h is a point.
    assert_eq!(limit(40.0, own, 60), 97);
    assert_eq!(limit(40.0, own, 150), 96);
}

#[test]
fn a_live_estimate_on_an_old_reading_is_not_judged() {
    let live = Live {
        reading: 40.0,
        estimate: Some(98.9),
        basis: Some("own".to_owned()),
        age: 5,
    };
    for (read_ago, judged) in [(Some(900), 98.0), (Some(901), 40.0), (None, 40.0)] {
        let mut window = Window {
            read_ago,
            ..window("short", 40.0, Some(6000))
        };
        window.judge_live(live.clone(), 98.0);
        assert_eq!(window.percent, judged, "{read_ago:?}");
        assert_eq!(window.reading(), 40.0);
    }
}

#[test]
fn an_idle_login_needs_room_for_the_work_that_comes() {
    let idle = window("short", 80.0, Some(900));
    assert_eq!(headroom(&idle, None, None).points, 5);
    let needed = headroom(&idle, None, Some(60.0));
    assert_eq!((needed.points, needed.burn), (20, Some((60.0, true))));
    assert_eq!(headroom(&idle, Some(3), Some(60.0)).points, 3);

    let leaving = [("short".to_owned(), 60.0)].into();
    let near = Login {
        account: "acme".to_owned(),
        windows: vec![Level {
            label: "short".to_owned(),
            percent: 80.0,
            resets_in: Some(900),
        }],
        state: State::Near,
        free_in: None,
    };
    assert_eq!(judge_logins(&[idle], &leaving, None), [near]);
}

prop_compose! {
    pub(in crate::gate) fn any_window()(
        id in prop::sample::select(vec!["short", "long", "other"]),
        percent in 0.0f64..110.0,
        resets_in in prop::option::of(0i64..700_000),
        half_hour in prop::option::of(-5.0f64..400.0),
        ten_minutes in prop::option::of(0.0f64..900.0),
        read_ago in prop::option::of(0i64..4_000),
        read_every in 60i64..=300,
        low_by in 0.0f64..2.0,
        refusing in prop::bool::weighted(0.1),
    ) -> Window {
        Window {
            half_hour, ten_minutes, read_ago, read_every, low_by, refusing,
            ..window(id, percent, resets_in)
        }
    }
}

proptest! {
    /// Never a go with a window at its limit, or refusing, that has not reset.
    #[test]
    fn a_full_window_is_never_a_go(
        windows in prop::collection::vec(any_window(), 0..6),
        cap in prop::option::of(0.0f64..=100.0),
        margin in 0i64..20,
    ) {
        let bar = Bar { cap, margin };
        let stop = pause(&windows, bar);
        let hits = |window: &Window| {
            let over = window.percent + window.low_by >= 100.0 && cap.is_none();
            let cap_hit = cap.is_some_and(|cap| window.percent >= cap);
            !window.is_due() && (window.refusing || over || cap_hit)
        };
        prop_assert!(stop.is_some() || !windows.iter().any(hits));
        if let Some(stop) = stop {
            let window = windows.iter().find(|window| {
                window.id == stop.id && window.percent == stop.percent
            });
            prop_assert!(window.is_some_and(|w| w.refusing || w.percent >= w.limit(bar)));
            // Nothing full is known to reset later than the pause says.
            for other in full(&windows, bar) {
                prop_assert!(other.resets_in <= stop.resets_in || stop.resets_in.is_none());
            }
        }
    }

    /// A go ends before any window is at its limit at the burn it was judged on, but
    /// for the minute that every go gets.
    #[test]
    fn a_go_is_over_before_the_limit(
        windows in prop::collection::vec(any_window(), 1..6),
        margin in 0i64..20,
    ) {
        let bar = Bar { cap: None, margin };
        let goes = |window: &Window| pause(std::slice::from_ref(window), bar).is_none();
        let windows: Vec<_> = windows.into_iter().filter(goes).collect();
        let life = go_life(go_end(&windows, bar).as_ref(), 900);
        prop_assert!((60.0..=900.0).contains(&life));
        for window in windows.iter().filter(|window| !window.is_due()) {
            let then = window.percent + window.burn().unwrap_or(0.0) * life / 3600.0;
            let resets_first = window.resets_in.is_some_and(|reset| (reset as f64) < life);
            prop_assert!(life == 60.0 || resets_first || then <= window.limit(bar) + 1e-6);
        }
    }

    #[test]
    fn a_limit_is_always_between_half_and_whole(window in any_window()) {
        prop_assert!((50..=99).contains(&window.safe_limit()));
    }
}

/// A limit of one model that nobody has seen yet stops whoever names none, and no other.
#[test]
fn a_limit_of_one_model_stops_that_model_by_any_of_its_names() {
    let names = |all: &[&str]| Counts::Models(all.iter().map(|it| (*it).to_owned()).collect());
    let named = |name: &str| Model::Named(name.to_owned());
    let limits = [
        Counts::Everything,
        names(&["Large"]),
        names(&["small-4", "agent-large-5-1"]),
        Counts::SomeModel,
    ];
    let bound = |model: Model| limits.each_ref().map(|limit| model.is_bound_by(limit));
    assert_eq!(bound(Model::Any), [true, true, true, true]);
    assert_eq!(bound(named("agent-large-5-1")), [true, true, true, false]);
    assert_eq!(bound(named("large")), [true, true, true, false]);
    assert_eq!(bound(named("small")), [true, false, true, false]);
    assert_eq!(bound(Model::Unclear), [true, false, false, false]);
}
