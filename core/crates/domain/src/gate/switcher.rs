//! A program that moves the login of this machine from one account to another, as far
//! as its heartbeat tells (R1 to R4).

use serde::{Deserialize, Serialize};

use super::{MINUTE_MS, SECOND_MS};
use crate::UtcMs;

/// What the switcher last wrote down. This program writes it down with a [`Wait`](super::Wait).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Heartbeat {
    pub updated: UtcMs,
    /// The login it is on.
    pub active: String,
    /// It has no login to move to.
    pub holding: bool,
    /// The logins it would move to.
    pub targets: Vec<String>,
    /// When one of its logins has room again.
    pub next_room: Option<UtcMs>,
    /// Whether a login that it is not on holds a reserve, by its own measure (H2). It says
    /// nothing of the login it is on. `None` where it says no such thing.
    pub spare: Option<bool>,
    /// When it expects one to. Only ever shown: nothing ends by it.
    pub next_spare: Option<UtcMs>,
}

/// What a switch would do for a pause (A5), as the verdict on file has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outlook {
    /// A running switcher has a login with room.
    Expected,
    /// It will have one before this login resets.
    Later,
    /// Another login has room, and nothing moves there by itself.
    Possible,
    /// A running switcher is still on this login and has not answered its limit yet:
    /// Pacer can read a limit minutes before the switcher looks again (R4).
    Pending,
    None,
}

/// A switcher whose heartbeat is older has stopped.
pub(super) const FRESH_MS: i64 = 3 * MINUTE_MS;
/// For how long a switch is waited for once the room it waited for is there, and for
/// how long a switcher that has not answered a limit yet is waited for (R4).
pub const ROOM_GRACE_MS: i64 = 10 * MINUTE_MS;
/// The furthest room that is waited for.
pub const ROOM_HOLD_DAYS: i64 = 7;

/// When the switcher will have room, and whether a wait holds until then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NextRoom {
    pub at: UtcMs,
    pub holds: bool,
}

impl Heartbeat {
    pub fn is_fresh(&self, now: UtcMs) -> bool {
        let age = now.0 - self.updated.0;
        -FRESH_MS < age && age <= FRESH_MS
    }

    /// Its next room, if that comes before `reset`. `due_since` is when it was first
    /// found due, from which on it is waited for a while longer.
    pub fn room_before(
        &self,
        reset: UtcMs,
        now: UtcMs,
        max_wait: i64,
        due_since: Option<UtcMs>,
    ) -> Option<NextRoom> {
        let at = self.next_room.filter(|at| self.holding && *at < reset)?;
        let until = due_since.unwrap_or(at).0 + ROOM_GRACE_MS;
        if until <= now.0 {
            return None;
        }
        let longest = (ROOM_HOLD_DAYS * 24 * 60 * MINUTE_MS).min(until - now.0);
        let holds = at.0 - now.0 <= longest.max(max_wait * SECOND_MS);
        Some(NextRoom { at, holds })
    }

    /// Since when its next room is due, by this clock or by its own: one that it
    /// names as about now is there already.
    pub(super) fn due_since(&self, now: UtcMs) -> Option<UtcMs> {
        let at = self.next_room?;
        if at <= now {
            return Some(now);
        }
        (at.0 <= self.updated.0 + FRESH_MS).then_some(at)
    }

    /// It has a login to move to from all of `accounts`. One that it is on already is
    /// no switch to come.
    pub fn expects_switch(&self, accounts: &[impl AsRef<str>]) -> bool {
        let other = |target: &String| !self.is_on(target) && !is_one_of(accounts, target);
        !self.holding && self.targets.iter().any(other)
    }

    /// It is still on one of `accounts` and neither holds nor has a login to move to. Under
    /// a pause of that login, it has not answered the limit yet: its own readings are
    /// older than Pacer's. On a login with room it is simply content.
    pub fn has_not_answered(&self, accounts: &[impl AsRef<str>]) -> bool {
        !self.holding && is_one_of(accounts, &self.active) && !self.expects_switch(accounts)
    }

    /// It says it has left `accounts`, which the readings may not show yet.
    pub(super) fn has_left(&self, accounts: &[impl AsRef<str>]) -> bool {
        !self.active.is_empty() && !accounts.is_empty() && !is_one_of(accounts, &self.active)
    }

    pub fn is_on(&self, account: &str) -> bool {
        same_login(account, &self.active)
    }

    /// Whether another login than `login`, the one this machine is on as far as is known, holds
    /// a reserve (H2). Only what it wrote lately, and wrote for that login: after a switch by
    /// hand it says what was so of the login before, until it writes again.
    pub fn has_spare(&self, now: UtcMs, login: Option<&str>) -> bool {
        let is_of_now = login.is_some_and(|login| self.is_on(login));
        self.spare == Some(true) && self.is_fresh(now) && is_of_now
    }

    /// Whether it would have work on `account`.
    pub fn uses(&self, account: &str) -> bool {
        self.is_on(account) || is_one_of(&self.targets, account)
    }
}

fn is_one_of(accounts: &[impl AsRef<str>], account: &str) -> bool {
    accounts
        .iter()
        .any(|other| same_login(other.as_ref(), account))
}

/// One is the other, or the first part of it, as people and switchers shorten them.
pub fn same_login(a: &str, b: &str) -> bool {
    !a.is_empty() && !b.is_empty() && (a.starts_with(b) || b.starts_with(a))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: UtcMs = UtcMs(1_768_381_200_000);

    fn beat() -> Heartbeat {
        Heartbeat {
            updated: NOW,
            active: "acme0000".to_owned(),
            holding: false,
            targets: vec![],
            next_room: None,
            spare: Some(true),
            next_spare: None,
        }
    }

    /// H2: only a switcher that says so now, of the login that this machine is on.
    #[test]
    fn spare_counts_only_while_it_is_said_of_the_login_in_use() {
        let is_spare = |beat: &Heartbeat, login: Option<&str>| beat.has_spare(NOW, login);
        let long = Some("acme0000-1111-2222");
        assert!(is_spare(&beat(), long));
        assert!(!is_spare(&beat(), None), "nobody knows the login");
        assert!(!is_spare(&beat(), Some("")), "nor here");
        assert!(!is_spare(&beat(), Some("globex00-1111")), "it moved");
        for spare in [None, Some(false)] {
            assert!(!is_spare(&Heartbeat { spare, ..beat() }, long));
        }
        let of_nobody = Heartbeat {
            active: String::new(),
            ..beat()
        };
        assert!(!is_spare(&of_nobody, long), "it names no login");
        for minutes in [-4, 4] {
            let updated = UtcMs(NOW.0 + minutes * MINUTE_MS);
            let old = Heartbeat { updated, ..beat() };
            assert!(!is_spare(&old, long), "{minutes} minutes off");
        }
        // When it expects some says nothing of whether there is.
        let soon = Heartbeat {
            spare: Some(false),
            next_spare: Some(UtcMs(NOW.0 - 1)),
            ..beat()
        };
        assert!(!is_spare(&soon, long));
    }
}
