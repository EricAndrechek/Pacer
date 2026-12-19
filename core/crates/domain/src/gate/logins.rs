//! Whether another login has room for the work on this one (A2, O2).

use std::collections::BTreeMap;

use super::{Bar, Counts, Window};

/// The points a window needs below its limit before everyone who waits goes on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Headroom {
    pub points: i64,
    /// The burn they come from, and whether that is the old login's. `None` when
    /// they were given, or are the fewest there are.
    pub burn: Option<(f64, bool)>,
}

const FEWEST_POINTS: i64 = 5;
/// Work that goes on should do so for this many seconds.
const RUNWAY: f64 = 1200.0;

/// `given` is `--resume-headroom`. The work moves with the sessions, so the burn of
/// the window they leave counts as much as that of the one they come to: judged by
/// itself, an idle login has room for everyone at once.
pub fn headroom(window: &Window, given: Option<i64>, old_burn: Option<f64>) -> Headroom {
    if let Some(points) = given {
        return Headroom { points, burn: None };
    }
    let here = window.burn().unwrap_or(0.0).max(0.0);
    let old = old_burn.unwrap_or(0.0).max(0.0);
    let burn = here.max(old);
    let points = (burn * RUNWAY / 3600.0).ceil() as i64;
    if points <= FEWEST_POINTS {
        return Headroom {
            points: FEWEST_POINTS,
            burn: None,
        };
    }
    Headroom {
        points,
        burn: Some((burn, old > here)),
    }
}

/// One window of a login, as it is told.
#[derive(Debug, Clone, PartialEq)]
pub struct Level {
    pub label: String,
    pub percent: f64,
    pub resets_in: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Room,
    /// Under every limit, but not by what the work needs.
    Near,
    Spent,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Login {
    pub account: String,
    pub windows: Vec<Level>,
    pub state: State,
    /// For one that is spent: seconds until the last of its full windows resets, as
    /// far as that is known.
    pub free_in: Option<i64>,
}

impl Login {
    /// How full its fullest window is.
    pub fn peak(&self) -> f64 {
        let levels = self.windows.iter().map(|window| window.percent);
        levels.fold(0.0, f64::max)
    }
}

/// Every login in `windows` by what counts all of its use: the cap of one model is not
/// the login's. `leaving` has the burns of the login that work would leave, by window.
pub fn judge_logins(
    windows: &[Window],
    leaving: &BTreeMap<String, f64>,
    given: Option<i64>,
) -> Vec<Login> {
    let counted = || {
        windows
            .iter()
            .filter(|window| window.counts == Counts::Everything)
    };
    let mut accounts: Vec<&str> = vec![];
    for window in counted() {
        if !accounts.contains(&window.account.as_str()) {
            accounts.push(&window.account);
        }
    }
    let judge = |account: &str| {
        let mut login = Login {
            account: account.to_owned(),
            windows: vec![],
            state: State::Room,
            free_in: None,
        };
        for window in counted().filter(|window| window.account == account) {
            login.windows.push(Level {
                label: window.label.clone(),
                percent: window.percent,
                resets_in: window.resets_in,
            });
            if window.is_due() {
                continue;
            }
            let left = window.limit(Bar::default()) - window.percent;
            let needed = headroom(window, given, leaving.get(&window.id).copied());
            if window.refusing || left <= 0.0 {
                login.state = State::Spent;
                login.free_in = login.free_in.max(window.resets_in);
            } else if left < needed.points as f64 && login.state == State::Room {
                login.state = State::Near;
            }
        }
        login
    };
    accounts.into_iter().map(judge).collect()
}
