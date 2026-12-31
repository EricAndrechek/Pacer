//! When to ask for an account's limits, and with which of its tokens. Only arithmetic on
//! times: measured on the Mac, and the same there (`docs/oauth-usage-endpoint.md`,
//! `OAuthPollScheduler.swift`).
//!
//! The server allows each token about one question in five minutes and says nothing of it.
//! Whoever asks more often is refused for half an hour. Three rules follow:
//!
//! - no token is asked with twice within [`EACH_TOKEN`], whoever asks;
//! - several tokens of one account take turns, evenly, so that its readings come every
//!   [`EACH_TOKEN`] divided by their number. The Mac's lanes came due together, seven or
//!   eight readings within a minute and then none for five (#350): here an account's
//!   questions are kept that far apart whatever each of its tokens would allow;
//! - where an account switcher asks with the same token, its questions count like ours, and
//!   we keep out of the way of its next one. But not for ever: one that asks all the time
//!   and is never answered would leave an account without any reading.

use pacer_domain::UtcMs;

const MINUTE: i64 = 60_000;

/// From one question with a token to the next. As often while nobody works here: a person
/// works elsewhere, or waits for a limit to be reset, and is to hear of that at once.
pub const EACH_TOKEN: i64 = 5 * MINUTE;
/// For this long another program may have the token to itself without a single answer.
const YIELD: i64 = 15 * MINUTE;

/// After a refusal, and twice as long after each one more.
const COOL: i64 = 5 * MINUTE;
const COOL_MOST: i64 = 60 * MINUTE;
/// After one that is about the account, such as that its organization does not allow it.
const FORBIDDEN_MOST: i64 = 6 * 60 * MINUTE;
/// No other program plans further ahead than this.
const NEXT_MOST: i64 = 24 * 60 * MINUTE;

const NEVER: i64 = i64::MIN / 2;

/// One token, as far as its turn depends on it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Lane {
    pub asked: Option<UtcMs>,
    /// Not before this.
    pub cooling: Option<UtcMs>,
    /// What an account switcher does with the same token.
    pub other: Option<Other>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Other {
    pub asked: Option<UtcMs>,
    pub answered: Option<UtcMs>,
    /// When it says that it asks next. One that is over did not work out yet.
    pub next: Option<UtcMs>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// With this one of the lanes.
    Ask(usize),
    /// Nothing before then.
    Wait(UtcMs),
}

fn or_never(at: Option<UtcMs>) -> i64 {
    at.map_or(NEVER, |at| at.0)
}

/// When a token was asked with and until when it is left alone, if a clock that was ahead
/// says so and is right by now: as if that had been just now. Whoever calls this keeps what
/// comes out. Said at every look, "just now" would be true until the wrong time has come.
#[must_use]
pub fn set_right(
    asked: Option<UtcMs>,
    cooling: Option<UtcMs>,
    times: u32,
    now: UtcMs,
) -> (Option<UtcMs>, Option<UtcMs>) {
    let ahead = ahead(asked, now);
    let cooling = cooling.map(
        |until| match until.0.saturating_sub(ahead).saturating_sub(now.0) {
            // The clock was set between the question and the answer.
            FORBIDDEN_MOST.. => cooldown(now, times.max(1), false, None),
            _ => UtcMs(until.0.saturating_sub(ahead)),
        },
    );
    (asked.map(|at| at.min(now)), cooling)
}

fn ahead(at: Option<UtcMs>, now: UtcMs) -> i64 {
    at.map_or(0, |at| at.0.saturating_sub(now.0).max(0))
}

impl Other {
    /// The same for what another program wrote.
    #[must_use]
    pub fn set_right(self, now: UtcMs) -> Self {
        let ahead = ahead(self.asked.max(self.answered), now);
        let next = |at: UtcMs| UtcMs(at.0.saturating_sub(ahead)).min(UtcMs(now.0 + NEXT_MOST));
        Self {
            asked: self.asked.map(|at| at.min(now)),
            answered: self.answered.map(|at| at.min(now)),
            next: self.next.map(next),
        }
    }
}

impl Lane {
    /// When this token may be asked with again.
    fn ready(&self, now: i64) -> i64 {
        let (cooling, asked) = (or_never(self.cooling), or_never(self.asked));
        let Some(other) = &self.other else {
            return cooling.max(asked + EACH_TOKEN);
        };
        let others = or_never(other.asked);
        let silent = now - or_never(self.asked.max(other.answered));
        if silent >= YIELD {
            // Nobody has had an answer with this token for a long time. Still not right
            // behind a question of the other's, where both were refused. But it may ask
            // every minute, so that is waited for once (on the Mac it can go on for ever).
            let behind = match silent < YIELD + EACH_TOKEN {
                true => others + EACH_TOKEN,
                false => NEVER,
            };
            return cooling.max(asked + EACH_TOKEN).max(behind);
        }
        let own = cooling.max(asked.max(others) + EACH_TOKEN);
        let Some(next) = other.next else {
            return own;
        };
        // One that is late wants to ask now, and needs the room all the more.
        let next = next.0.max(now);
        match next - own.max(now) >= EACH_TOKEN {
            true => own,
            false => own.max(next + EACH_TOKEN),
        }
    }
}

/// How far apart the tokens of one account take turns: evenly, among those that have one.
/// Others in a long cooldown would leave holes.
pub fn turns(lanes: &[Lane], now: UtcMs) -> i64 {
    let soon = now.0 + EACH_TOKEN;
    let in_turn = lanes.iter().filter(|lane| lane.ready(now.0) <= soon);
    EACH_TOKEN / i64::try_from(in_turn.count().max(1)).unwrap_or(1)
}

/// For the tokens of one account, with at least `apart` from one question to the next.
/// `lanes` is not empty.
pub fn decide(lanes: &[Lane], apart: i64, now: UtcMs) -> Decision {
    let last = lanes.iter().filter_map(|lane| lane.asked).max();
    let its_turn = or_never(last) + apart;
    let soonest = lanes.iter().map(|lane| lane.ready(now.0)).min();
    let next = its_turn.max(soonest.unwrap_or(now.0 + apart));
    if now.0 < next {
        return Decision::Wait(UtcMs(next));
    }
    let ready = lanes.iter().enumerate();
    let ready = ready.filter(|(_, lane)| lane.ready(now.0) <= now.0);
    // The one that waited longest.
    let first = ready.min_by_key(|(_, lane)| lane.asked);
    first.map_or(Decision::Wait(UtcMs(now.0 + apart)), |(nth, _)| {
        Decision::Ask(nth)
    })
}

/// When each of the tokens of one account is asked with next, if nothing changes: as if
/// every question from now on were answered.
pub fn upcoming(lanes: &[Lane], now: UtcMs) -> Vec<Option<UtcMs>> {
    let mut lanes = lanes.to_vec();
    let mut next = vec![None; lanes.len()];
    let mut at = now;
    for _ in 0..lanes.len() * 4 {
        if next.iter().all(Option::is_some) {
            break;
        }
        match decide(&lanes, turns(&lanes, at), at) {
            Decision::Ask(nth) => {
                next[nth].get_or_insert(at);
                lanes[nth].asked = Some(at);
                lanes[nth].cooling = None;
            }
            Decision::Wait(until) => at = until.max(UtcMs(at.0 + 1)),
        }
    }
    next
}

/// Until when to leave a token alone after it was refused for the `times`th time running.
/// `asked_to` is what the server asked for, which so far was always nothing.
pub fn cooldown(now: UtcMs, times: u32, forbidden: bool, asked_to: Option<i64>) -> UtcMs {
    let most = if forbidden { FORBIDDEN_MOST } else { COOL_MOST };
    let doubled = COOL.saturating_mul(1 << times.saturating_sub(1).min(16));
    UtcMs(now.0 + doubled.max(asked_to.unwrap_or(0)).min(most))
}

#[cfg(test)]
mod tests;
