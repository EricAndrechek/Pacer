//! That a limit was reset before its time. A provider does that for everybody now and then,
//! and an account can have resets of its own to use: the second is no news to whoever did it.
//! What the other accounts did at that moment tells the two apart.

use std::ops::Range;

use pacer_domain::{UtcMs, same_cycle};
use pacer_ports::Notice;
use serde::{Deserialize, Serialize};

use crate::limits::Judged;
use crate::{DAY_MS, Elsewhere, HOUR_MS, Level, Limit, MINUTE_MS, words};

/// As good as empty. Work goes on after a reset, and the first answer counts already.
const LOW: f64 = 5.0;
/// From where a fall says something. A short limit is filled and emptied so often that it
/// takes more.
const HIGH_OF_DAYS: f64 = 15.0;
const HIGH_OF_HOURS: f64 = 25.0;
/// It stays low for this long, or it was one wrong answer.
const SURE_MS: i64 = 4 * MINUTE_MS;
/// And before that it had this long to go, or it was reset when it was due. Limits are read
/// every few minutes, so the last level before a reset that was due is closer to it than this.
const LEAD_MS: i64 = 30 * MINUTE_MS;
/// Servers give one moment a little differently each time.
const JITTER_MS: i64 = 5 * MINUTE_MS;

/// Falls of two accounts that are this close together are one thing.
const TOGETHER_MS: i64 = HOUR_MS;
/// From where the level of another account says something.
const IS_USED: f64 = 10.0;
/// For another account to be asked, before it is told without.
const AWAITED_MS: i64 = 20 * MINUTE_MS;

/// A limit that fell in the middle of its window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Fell {
    from: f64,
    to: f64,
    at: UtcMs,
    /// When it was to be reset, as was said before it fell.
    resets: UtcMs,
    /// Since then somebody said that there is no such moment.
    is_cleared: bool,
    is: Is,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Is {
    /// Once. It may be a wrong answer.
    Seen,
    Sure,
    /// All that there is to say of it was said. Once in a window is enough.
    Told,
}

/// Whose doing it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cause {
    Provider,
    /// They used a reset that they had, and know of it.
    Owner,
    Unclear,
    /// Another account may tell in a moment.
    Undecided,
}

impl Fell {
    fn between(before: Level, level: Level, length_ms: i64) -> Option<Self> {
        let resets = before.resets?;
        let high = match is_of_days(length_ms) {
            true => HIGH_OF_DAYS,
            false => HIGH_OF_HOURS,
        };
        let is_early = resets.0 - before.at.0 >= LEAD_MS;
        let fell = Self {
            from: before.percent,
            to: level.percent,
            at: level.at,
            resets,
            is_cleared: level.resets.is_none(),
            is: Is::Seen,
        };
        (before.percent >= high && is_early && fell.holds_at(level)).then_some(fell)
    }

    /// Whether `level` is as low, and of the same window.
    fn holds_at(&self, level: Level) -> bool {
        let stays = |resets: UtcMs| resets.0.abs_diff(self.resets.0) <= JITTER_MS.unsigned_abs();
        level.percent <= LOW && level.resets.is_none_or(stays)
    }
}

/// What the level of a window says that was read after `before`, in the same window. Says
/// whether it is sure from now on that it fell.
pub(crate) fn follow(fell: &mut Option<Fell>, before: Level, level: Level, length: i64) -> bool {
    match fell {
        None => *fell = Fell::between(before, level, length),
        Some(known) if known.is != Is::Seen => {}
        Some(known) if known.holds_at(level) => {
            known.to = level.percent;
            known.is_cleared |= level.resets.is_none();
            if level.at.0 - known.at.0 >= SURE_MS {
                known.is = Is::Sure;
                return true;
            }
        }
        Some(_) => *fell = None,
    }
    false
}

/// Says that the limit was reset early, once it is sure and clear enough whose doing it was.
pub fn judge(of: &mut Judged) {
    let sure = of.known.fell.clone().filter(|fell| fell.is == Is::Sure);
    let Some(mut fell) = sure else {
        return;
    };
    let cause = cause(&fell, of);
    if cause == Cause::Undecided {
        return;
    }
    fell.is = Is::Told;
    let notice = notice(&fell, cause, of.limit, &of.label());
    of.known.fell = Some(fell);
    if let Some(notice) = notice.filter(|_| of.wants.early_reset) {
        of.tell(notice);
    }
}

fn cause(fell: &Fell, of: &Judged) -> Cause {
    // A reset of one's own leaves the moment of the next where it was. A short limit has none
    // while nobody uses it, so there that says nothing.
    let is_provider = fell.is_cleared && is_of_days(of.limit.length_ms);
    if is_provider || of.limit.account.is_none() {
        return Cause::Provider;
    }
    // With the levels before and after a fall at either end.
    let margin = TOGETHER_MS + LEAD_MS;
    let around = UtcMs(fell.at.0 - margin)..UtcMs(fell.at.0 + margin);
    let elsewhere = (of.facts.elsewhere)(of.limit, around);
    decide(fell.at, &elsewhere, of.facts.now)
}

fn decide(at: UtcMs, elsewhere: &[Elsewhere], now: UtcMs) -> Cause {
    let together = around(at);
    let mut falls = elsewhere.iter().flat_map(falls);
    if falls.any(|fall| together.contains(&fall)) {
        return Cause::Provider;
    }
    let same = elsewhere.iter().filter(|it| it.is_same);
    let says: Vec<_> = same.map(|it| testimony(&it.levels, at)).collect();
    if says.contains(&Testimony::StayedUp) {
        Cause::Owner
    } else if says.contains(&Testimony::Awaited) && now.0 - at.0 < AWAITED_MS {
        Cause::Undecided
    } else {
        Cause::Unclear
    }
}

/// An hour to each side, both ends with it.
fn around(at: UtcMs) -> Range<UtcMs> {
    UtcMs(at.0 - TOGETHER_MS)..UtcMs(at.0 + TOGETHER_MS + 1)
}

/// What the limit of another account has to say of a fall at that time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Testimony {
    /// It did not fall, so the provider did not reset everybody's.
    StayedUp,
    /// It was in use, and was not asked since.
    Awaited,
    Nothing,
}

fn testimony(levels: &[Level], at: UtcMs) -> Testimony {
    let together = around(at);
    let near = levels.iter().filter(|level| together.contains(&level.at));
    let (before, after): (Vec<&Level>, Vec<&Level>) = near.partition(|level| level.at < at);
    let before = before.into_iter().max_by_key(|level| level.at);
    let after = after.into_iter().min_by_key(|level| level.at);
    match (before.filter(|level| level.percent >= IS_USED), after) {
        (None, _) => Testimony::Nothing,
        (Some(_), None) => Testimony::Awaited,
        (Some(before), Some(after)) if after.percent >= before.percent / 2.0 => Testimony::StayedUp,
        _ => Testimony::Nothing,
    }
}

/// When a limit of another account fell to nothing in the middle of a window, and stayed
/// there. Stricter than for the limit in question: a larger plan makes a level smaller too.
fn falls(of: &Elsewhere) -> Vec<UtcMs> {
    const NOTHING: f64 = 1.0;
    let of_three = of.levels.windows(3).filter_map(|levels| {
        let [before, low, next] = levels else {
            return None;
        };
        let resets = before.resets.zip(low.resets);
        let is_open = resets.is_some_and(|(cycle, resets)| {
            let same = same_cycle(Some(resets), cycle, of.length_ms);
            same && resets.0 - low.at.0 >= JITTER_MS
        });
        let fell = before.percent >= IS_USED && low.percent <= NOTHING;
        (fell && is_open && next.percent < before.percent / 2.0).then_some(low.at)
    });
    of_three.collect()
}

fn is_of_days(length_ms: i64) -> bool {
    length_ms >= DAY_MS
}

/// Only where it is sure that the provider did it, it says so.
fn notice(fell: &Fell, cause: Cause, limit: &Limit, label: &str) -> Option<Notice> {
    let (from, to) = (words::whole(fell.from), words::whole(fell.to));
    let name = &limit.label;
    match cause {
        Cause::Provider => {
            let realm = limit.account.as_ref().map(|account| account.realm());
            let provider = realm.map_or("The provider".to_owned(), words::name);
            Some(Notice {
                title: format!("Pacer: {name} limit reset early"),
                body: format!(
                    "{provider} appears to have reset limits ahead of schedule — {name} usage \
                     dropped from {from}% to {to}% without your reset day moving. You've got \
                     headroom again."
                ),
                ..Notice::default()
            })
        }
        Cause::Unclear => Some(Notice {
            title: format!("Pacer {label} limit reset"),
            body: format!(
                "Usage went from {from}% to {to}% before the scheduled reset, which hasn't moved."
            ),
            is_quiet: true,
            ..Notice::default()
        }),
        Cause::Owner | Cause::Undecided => None,
    }
}

#[cfg(test)]
mod tests;
