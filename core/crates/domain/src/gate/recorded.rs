//! Whether a verdict on file still holds, and whether it answers the one who asks (S3,
//! S4).

use super::names_match;
use crate::UtcMs;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Go,
    Paused,
    /// What a gate leaves that could not read the limits, and anything else.
    Unknown,
}

/// Where a gate was told to stop.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Cap {
    Safe,
    At(f64),
    /// What is on file is neither.
    Unreadable,
}

/// A verdict as it was written down.
#[derive(Debug, Clone, PartialEq)]
pub struct Recorded {
    pub status: Status,
    /// To the second. `None` when the file does not say it readably.
    pub written: Option<UtcMs>,
    pub go_until: Option<UtcMs>,
    /// From when it was written, in seconds.
    pub resets_in: Option<i64>,
    /// Empty when it judged every model.
    pub model: String,
    /// The gate looked up its model by itself.
    pub auto_model: bool,
    pub cap: Cap,
    pub margin: i64,
    /// The account it was told to judge, empty when it found one by itself.
    pub account_flag: String,
    /// The default login when it was written.
    pub login: String,
    pub follows_login: bool,
    /// A pause for want of spare capacity (H1), and of no limit.
    pub for_spare: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stale {
    Missing,
    Undated,
    /// The clock was set back.
    Future,
    /// By how many seconds it is old.
    Old(i64),
    /// The machine is on this login now.
    LoginMoved(String),
    /// The window it paused for has reset.
    Expired,
    /// A go that has reached its end.
    Spent(UtcMs),
    /// Whether there is spare capacity for this work is otherwise now (H7): it waited for some
    /// and need not, or it ran on some that is gone. Only who reads the heartbeat and the
    /// setting can tell.
    SpareChanged,
}

/// Two clocks, or one that is corrected, may differ by this many seconds.
pub const CLOCK_SKEW: i64 = 60;

impl Recorded {
    /// Pacer may be back in a moment, and an answer it could not give must not hold
    /// longer than that.
    pub fn max_age(&self, asked: i64) -> i64 {
        match self.status {
            Status::Unknown => asked.min(60),
            Status::Go | Status::Paused => asked,
        }
    }

    pub fn age(&self, now: UtcMs) -> Option<i64> {
        let seconds = |at: UtcMs| at.0.div_euclid(1_000);
        self.written.map(|written| seconds(now) - seconds(written))
    }

    /// `login` is the default login now, when that is known.
    pub fn stale(&self, now: UtcMs, max_age: i64, login: Option<&str>) -> Option<Stale> {
        let Some(age) = self.age(now) else {
            return Some(Stale::Undated);
        };
        if age < -CLOCK_SKEW {
            return Some(Stale::Future);
        }
        // A switch ends no wait for spare capacity: where there is some is the switcher's to say.
        let follows = self.follows_login && !self.for_spare;
        let moved = login.filter(|login| follows && *login != self.login);
        // Before its age: a pause of another login is judged as whoever waits it out holds it,
        // however old it is (S3), and one that is only old by the limit of now.
        if let Some(login) = moved {
            return Some(Stale::LoginMoved(login.to_owned()));
        }
        if age > self.max_age(max_age) {
            return Some(Stale::Old(age));
        }
        match (self.status, self.resets_in, self.go_until) {
            (Status::Paused, Some(seconds), _) if age >= seconds && !self.for_spare => {
                Some(Stale::Expired)
            }
            (Status::Go, _, Some(until)) if now >= until => Some(Stale::Spent(until)),
            _ => None,
        }
    }

    /// The first thing in which it is not the verdict asked for.
    pub fn mismatch(&self, wanted: &Wanted) -> Option<Mismatch> {
        let judged_all = self.model.is_empty() || self.model == "all";
        let same_model = match wanted.model {
            None => true,
            Some("all") => judged_all,
            Some(model) => !judged_all && names_match(&self.model, model),
        };
        if !same_model {
            return Some(Mismatch::Model);
        }
        if wanted.margin.is_some_and(|margin| margin != self.margin) {
            return Some(Mismatch::Margin);
        }
        if wanted.cap.is_some_and(|cap| cap != self.cap) {
            return Some(Mismatch::Cap);
        }
        let account = wanted.account.filter(|account| !account.is_empty());
        if account.is_some_and(|account| account != self.account_flag) {
            return Some(Mismatch::Account);
        }
        None
    }
}

/// What the one who asks said. `None` is taken as it is on file.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Wanted<'a> {
    /// `all` is every model at once.
    pub model: Option<&'a str>,
    pub margin: Option<i64>,
    pub cap: Option<Cap>,
    pub account: Option<&'a str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mismatch {
    Model,
    Margin,
    Cap,
    Account,
}
