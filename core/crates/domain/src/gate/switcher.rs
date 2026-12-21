//! A program that moves the login of this machine from one account to another, as far
//! as its heartbeat tells (R1 to R4).

use super::{MINUTE_MS, SECOND_MS};
use crate::UtcMs;

/// What the switcher last wrote down.
#[derive(Debug, Clone, PartialEq, Eq)]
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
