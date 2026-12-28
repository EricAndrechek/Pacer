//! Most readings say what the last one said: every session of an account repeats it
//! after each answer, and every redraw of a statusline. Stored as they come they would
//! outnumber the requests.

use std::collections::{BTreeMap, BTreeSet};

use super::left::Moments;
use pacer_domain::{
    AccountId, AccountLink, FactKey, LimitModel, LimitReading, SessionId, UNDER_WAY_MS, UtcMs,
    WindowKind, same_cycle,
};

/// A limit that does not move is still written this often, to show it was watched.
/// Meanwhile it moved by less than one step, so nothing is wrong by more.
const STILL_THERE_MS: i64 = 5 * 60_000;

/// An answer does not arrive so late. What is older came after the clock was set back, and
/// what was read before is of no time that can be compared.
const SET_BACK_MS: i64 = 10 * 60_000;

/// What to remember of what is not heard of any more: longer than any pause in a day's
/// work. Looked at only when there is more than a day's work leaves.
const FORGET_AFTER_MS: i64 = 24 * 3_600_000;
const MANY: usize = 2_000;

/// Two sessions, or one that changed its login, can be at one level of two accounts. Those
/// differ in when they reset. Servers give one moment a little differently each time.
const SAME_MOMENT_MS: u64 = 60_000;

/// What a window without a length is taken for when two resets are compared.
const UNKNOWN_LENGTH_MS: i64 = 3_600_000;

/// Passes on each reading that says something new. The last of those that did not is
/// held, and passed on when the limit moves or resets: what it showed until the end
/// matters, both for how fast it was used and for how far it got.
#[derive(Default)]
pub struct Repeats {
    limits: BTreeMap<FactKey, Last>,
    accounts: BTreeMap<SessionId, Answered>,
    /// Which models a limit's number was told with. A few, as there are few models.
    models: BTreeSet<LimitModel>,
}

/// Whose the last answer of a session was.
struct Answered {
    at: UtcMs,
    account: AccountId,
    /// When the last one was that was passed on.
    told: UtcMs,
}

struct Last {
    kept: LimitReading,
    held: Option<LimitReading>,
}

impl Repeats {
    /// What to store now that `reading` was taken, oldest first.
    pub fn take(&mut self, reading: LimitReading) -> Vec<LimitReading> {
        if self.is_told_by_plugin(&reading) {
            return vec![];
        }
        // Something else than its answers speaks for this session now. Its next one says
        // again whose it is.
        let is_unheard = reading.account.is_none() && !reading.undated;
        if let Some(session) = reading.session.as_ref().filter(|_| is_unheard) {
            self.accounts.remove(session);
        }
        self.forget(reading.at);
        // Whose a number is, is news whatever the level.
        let model = reading.model_of_number();
        let names_model = model.is_some_and(|model| self.models.insert(model));
        let series = reading.series();
        let Some(last) = self.limits.get_mut(&series) else {
            let kept = reading.clone();
            self.limits.insert(series, Last { kept, held: None });
            return vec![reading];
        };
        let newest = last.held.as_ref().map_or(last.kept.at, |held| held.at);
        if reading.at.0 < newest.0 - SET_BACK_MS {
            let kept = reading.clone();
            *last = Last { kept, held: None };
            return vec![reading];
        }
        if !names_model && says_the_same(&last.kept, &reading) {
            if reading.at <= newest {
                return vec![];
            }
            if reading.at.0 - last.kept.at.0 < STILL_THERE_MS {
                last.held = Some(reading);
                return vec![];
            }
            last.held = None;
        } else if reading.at < newest {
            // Two answers overtook each other. It happened, and is not the latest.
            return vec![reading];
        }
        let held = last.held.take();
        last.kept = reading.clone();
        held.into_iter().chain([reading]).collect()
    }

    /// Everything held, for someone who asks and will not be here for what comes next.
    pub fn rest(&mut self) -> Vec<LimitReading> {
        let mut rest = Vec::new();
        for last in self.limits.values_mut() {
            if let Some(held) = last.held.take() {
                last.kept = held.clone();
                rest.push(held);
            }
        }
        rest
    }

    /// What is held of each limit: it did not move since then, and that is when it was looked
    /// at last.
    pub fn held(&self) -> impl Iterator<Item = &LimitReading> {
        self.limits.values().filter_map(|last| last.held.as_ref())
    }

    /// Whether the session's account is another than at its last answer, or that it is the same
    /// says something: where the computer `left` that login, an answer of it can have been on its
    /// way for a while, and only a later one says that the session stayed there. At each change
    /// after that it is taken for one that went along until it answers again. So the first of
    /// each is new, and until then each that `is_refused`, which is waited after: three for a
    /// login that was left and one for each later change, however many answers there are.
    pub fn is_new_link(
        &mut self,
        link: &AccountLink,
        is_refused: bool,
        left: impl FnOnce(&AccountId) -> Option<Moments>,
    ) -> bool {
        let (Some(session), Some(account)) = (&link.session, &link.account) else {
            return true;
        };
        let at = link.at;
        let last = self.accounts.get(session);
        let is_new = match last.filter(|last| last.account == *account) {
            None => true,
            Some(last) => left(account).is_some_and(|Moments { left, changed }| {
                let stayed = UtcMs(left.0 + UNDER_WAY_MS + 1);
                let is_first_since = |moment| last.told < moment && at >= moment;
                let is_first = [left, stayed, changed].into_iter().any(is_first_since);
                at >= left && (is_first || is_refused && at < stayed)
            }),
        };
        let told = last.filter(|_| !is_new).map_or(at, |last| last.told);
        let account = account.clone();
        let answered = Answered { at, account, told };
        self.accounts.insert(session.clone(), answered);
        is_new
    }

    /// The statusline shows the session's limits again, coarser and without the
    /// account, just after the plugin reported them. Not so what the plugin sends when it
    /// hears no answers: that is of an account it cannot name.
    fn is_told_by_plugin(&self, reading: &LimitReading) -> bool {
        reading.account.is_none()
            && !reading.unheard
            && reading.session.as_ref().is_some_and(|session| {
                let told = self.accounts.get(session);
                let just_after = -SET_BACK_MS..STILL_THERE_MS;
                told.is_some_and(|told| just_after.contains(&(reading.at.0 - told.at.0)))
            })
    }

    fn forget(&mut self, now: UtcMs) {
        let recent = |at: UtcMs| now.0 - at.0 < FORGET_AFTER_MS;
        if self.limits.len() > MANY {
            self.limits.retain(|_, last| recent(last.kept.at));
        }
        if self.accounts.len() > MANY {
            self.accounts.retain(|_, last| recent(last.at));
        }
    }
}

fn says_the_same(a: &LimitReading, b: &LimitReading) -> bool {
    let length = a.length_ms.unwrap_or(UNKNOWN_LENGTH_MS);
    let has_cycles = !matches!(a.kind, WindowKind::Continuous | WindowKind::None);
    let is_nameless = a.account.is_none() && has_cycles;
    let cycle = match (a.resets, b.resets) {
        (Some(a), Some(b)) if is_nameless => a.0.abs_diff(b.0) < SAME_MOMENT_MS,
        (Some(a), b @ Some(_)) => same_cycle(b, a, length),
        (None, None) => true,
        _ => false,
    };
    cycle
        && a.amount == b.amount
        && a.refusing == b.refusing
        && a.at_end == b.at_end
        && a.extras == b.extras
}

#[cfg(test)]
mod tests;
