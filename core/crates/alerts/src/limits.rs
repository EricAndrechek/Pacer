//! That a limit fills, and that it was reset. There is one notice for each limit and
//! account, and it is gone once the limit is reset.

use std::collections::BTreeMap;

use pacer_domain::{UtcMs, same_cycle};
use pacer_ports::Notice;

use crate::memory::{GRACE_MS, OfLimit, Showing};
use crate::{Facts, Limit, MINUTE_MS, Memory, Say, Wants, early, words};

/// Between two readings that are further apart nobody looked, as while the computer was
/// asleep.
const UNWATCHED_MS: i64 = 30 * MINUTE_MS;

/// A limit that was fuller than this and is emptier than that after its reset is one that
/// somebody waited for.
const WAS_FULL: f64 = 50.0;
const IS_EMPTY: f64 = 10.0;

/// A reading so many points under a line that an estimate told of shows that it was wrong.
const DOUBTED_BY: f64 = 2.0;

pub fn judge(facts: &Facts, wants: &Wants, memory: &mut Memory, say: &mut Say) {
    memory.forget_old(facts.now);
    for limit in facts.limits {
        let Some(shown) = limit.names.first() else {
            continue;
        };
        let known = match memory.take(limit) {
            Some(mut known) => {
                let mut of = Judged {
                    limit,
                    facts,
                    wants,
                    known: &mut known,
                    say,
                };
                of.look();
                of.estimate();
                early::judge(&mut of);
                known
            }
            // Seen for the first time, it only says where it stands.
            None => OfLimit {
                agent: limit.agent.clone(),
                account: limit.account.clone(),
                limit: shown.clone(),
                length_ms: limit.length_ms,
                since: facts.now,
                level: limit.level,
                ends: limit.level.resets,
                said: BTreeMap::new(),
                estimated: BTreeMap::new(),
                doubted: BTreeMap::new(),
                showing: None,
                fell: None,
            },
        };
        memory.limits.push(known);
    }
    // Also of a limit that is not there any more.
    for known in &mut memory.limits {
        let until = known.showing.as_ref().and_then(|it| it.until);
        if until.is_some_and(|until| until.0.saturating_add(GRACE_MS) <= facts.now.0) {
            let gone = known.showing.take();
            say.withdraw.extend(gone.map(|it| it.id));
        }
    }
}

/// One limit while it is judged.
pub struct Judged<'a> {
    pub limit: &'a Limit,
    pub facts: &'a Facts<'a>,
    pub wants: &'a Wants,
    pub known: &'a mut OfLimit,
    pub say: &'a mut Say,
}

impl Judged<'_> {
    fn look(&mut self) {
        let (level, before) = (self.limit.level, self.known.level);
        if level.at <= before.at {
            return;
        }
        if level.at < self.known.since {
            (self.known.level, self.known.ends) = (level, level.resets);
            return;
        }
        let length = self.limit.length_ms;
        let ended = self.known.ends.filter(|ends| match level.resets {
            Some(_) => !same_cycle(level.resets, *ends, length),
            None => level.at >= *ends,
        });
        let is_unwatched = |since: UtcMs| level.at.0 - since.0 > UNWATCHED_MS;
        let is_late = is_unwatched(before.at);
        self.known.level = level;
        if let Some(ended) = ended {
            self.known.ends = level.resets;
            self.is_reset();
            self.known.fell = None;
            // Of one that was reset while nobody looked, all of that is over.
            if is_late && is_unwatched(ended) {
                return;
            }
        } else {
            self.known.ends = level.resets.or(self.known.ends);
            // Whose of several accounts it is decides whether anybody is told.
            if self.limit.is_in_front && early::follow(&mut self.known.fell, before, level, length)
            {
                self.is_reset();
            }
        }
        if level.resets.is_some_and(|resets| resets <= self.facts.now) {
            return; // it is of a window that has ended since
        }
        // Well under a line that an estimate told of: the estimate was wrong there, and the
        // reading that comes to it is told of.
        self.doubt(|at| f64::from(at) - level.percent >= DOUBTED_BY);
        // Without a moment of its reset it may still be what was said of the window before.
        let is_new = ended.is_some() && level.resets.is_some();
        let from = if is_new { 0.0 } else { before.percent };
        let is_quiet = ended.is_none() && self.wants.is_muted(self.limit, self.facts.now);
        let since = (ended.is_none() && is_late).then_some(before.at);
        let is_told = self.fills(from, since, is_quiet);
        let is_free = before.percent >= WAS_FULL && level.percent <= IS_EMPTY;
        if ended.is_some() && is_free && !is_told && self.wants.reset {
            let next = level.resets.map_or(String::new(), |resets| {
                let when = words::until(resets, self.facts.now);
                format!(" Next reset {when}.")
            });
            let percent = words::whole(level.percent);
            self.tell(Notice {
                title: format!("Pacer {} limit reset", self.label()),
                body: format!("You're back to {percent}%.{next}"),
                is_quiet: true,
                ..Notice::default()
            });
        }
    }

    /// Whether it says that the level came to one of the percentages that somebody wants to
    /// be told at. Of several it is about the highest. `since` is when somebody looked last,
    /// if that is long ago.
    fn fills(&mut self, from: f64, since: Option<UtcMs>, is_quiet: bool) -> bool {
        let percent = self.limit.level.percent;
        let now = self.facts.now;
        self.forget_closed(now);
        let alert = self.wants.limit(self.limit);
        let is_reached = |at: u8| from < f64::from(at) && f64::from(at) <= percent;
        let reached = alert
            .at
            .into_iter()
            .filter(|at| alert.on && is_reached(*at));
        let is_new = |at: &u8| !self.known.said.contains_key(at);
        let reached: Vec<u8> = reached.filter(is_new).collect();
        self.known.said.extend(reached.iter().map(|at| (*at, now)));
        // What an estimate told of first is not told again.
        let estimated = &self.known.estimated;
        let told = reached.iter().filter(|at| !estimated.contains_key(at));
        let Some(highest) = told.max().copied() else {
            return false;
        };
        if is_quiet {
            return false;
        }
        let (label, percent) = (self.label(), words::whole(percent));
        let body = match since {
            Some(since) => format!(
                "{label} usage reached {percent}% while Pacer wasn't reading ({}%, {}).",
                words::whole(from),
                words::ago(self.limit.level.at.0 - since.0)
            ),
            None => format!("{label} usage hit {percent}% (threshold {highest}%)."),
        };
        self.tell(Notice {
            title: "Pacer rate-limit warning".to_owned(),
            body,
            mute: Some(self.known.mute(now)),
            ..Notice::default()
        });
        true
    }

    /// That a live estimate came to a percentage that somebody wants to be told at, where they
    /// asked for that (`alert.estimates`): of several, the highest. Only of the window that
    /// was read last, never a reset: those wait for readings. Told once, as is what the
    /// readings reach; and that it is an estimate.
    fn estimate(&mut self) {
        // Where it stood down, or nobody wants alerts by it any more, without a reading coming
        // to what it told of: nobody can tell that it was right, and the reading is told of.
        if self.limit.estimate_down || !self.wants.estimates() {
            self.doubt(|_| true);
        }
        let Some(whole) = self.limit.estimate.filter(|_| self.wants.estimates()) else {
            return;
        };
        let (level, now) = (self.limit.level, self.facts.now);
        let is_its = self.known.level == level;
        if !is_its || level.resets.is_some_and(|resets| resets <= now) {
            return;
        }
        self.forget_closed(now);
        let alert = self.wants.limit(self.limit);
        let is_reached = |at: u8| level.percent < f64::from(at) && f64::from(at) <= whole;
        let known = &self.known;
        let is_new = |at: &u8| {
            let told = [&known.said, &known.estimated, &known.doubted];
            !told.iter().any(|told| told.contains_key(at))
        };
        let reached = alert
            .at
            .into_iter()
            .filter(|at| alert.on && is_reached(*at));
        let reached: Vec<u8> = reached.filter(is_new).collect();
        let Some(highest) = reached.iter().max().copied() else {
            return;
        };
        self.known
            .estimated
            .extend(reached.iter().map(|at| (*at, now)));
        if self.wants.is_muted(self.limit, now) {
            return;
        }
        let (label, percent) = (self.label(), words::whole(whole));
        self.tell(Notice {
            title: "Pacer rate-limit warning".to_owned(),
            body: format!("{label} usage is estimated at {percent}% (threshold {highest}%)."),
            mute: Some(self.known.mute(now)),
            ..Notice::default()
        });
    }

    /// Where nothing says when it is reset, it counts as that after its length.
    fn forget_closed(&mut self, now: UtcMs) {
        if self.known.ends.is_none() {
            let length = self.limit.length_ms;
            let is_open = |at: &mut UtcMs| at.0.saturating_add(length) > now.0;
            self.known.said.retain(|_, at| is_open(at));
            self.known.estimated.retain(|_, at| is_open(at));
            self.known.doubted.retain(|_, at| is_open(at));
        }
    }

    /// What an estimate told of first and no reading came to, where `is_wrong`, is doubted.
    fn doubt(&mut self, is_wrong: impl Fn(u8) -> bool) {
        let known = &mut *self.known;
        let unconfirmed = known.estimated.keys().copied();
        let wrong: Vec<u8> = unconfirmed
            .filter(|at| !known.said.contains_key(at) && is_wrong(*at))
            .collect();
        for at in wrong {
            if let Some(when) = known.estimated.remove(&at) {
                known.doubted.insert(at, when);
            }
        }
    }

    /// What was said of the window that is over is not true any more, and what comes is told
    /// of again.
    pub fn is_reset(&mut self) {
        self.known.said.clear();
        self.known.estimated.clear();
        self.known.doubted.clear();
        let gone = self.known.showing.take();
        self.say.withdraw.extend(gone.map(|it| it.id));
        let muted = self.wants.mutes(self.limit, self.facts.now);
        self.say.unmute.extend(muted);
    }

    /// Takes the place of what was told of the limit before.
    pub fn tell(&mut self, notice: Notice) {
        let Limit { agent, account, .. } = self.limit;
        let account = account.as_ref().map_or("", |account| account.as_str());
        let id = match &self.known.showing {
            Some(showing) => showing.id.clone(),
            None => format!("limit/{agent}/{account}/{}", self.known.limit),
        };
        self.known.showing = Some(Showing {
            id: id.clone(),
            until: self.known.ends,
        });
        self.say.withdraw.retain(|gone| *gone != id);
        self.say.post.retain(|other| other.id != id);
        self.say.post.push(Notice { id, ..notice });
    }

    /// The limit, and whose it is where there are several accounts.
    pub fn label(&self) -> String {
        match &self.limit.account_label {
            Some(account) => format!("{} · {account}", self.limit.label),
            None => self.limit.label.clone(),
        }
    }
}

#[cfg(test)]
mod tests;
