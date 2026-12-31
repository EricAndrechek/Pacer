//! Waiting out a pause, one look at the limits after the other (T2 to T7, A1, A2, H4).
//!
//! A [`Wait`] is told what each look found and answers what to say, what to write
//! down and whether it is over. It never sleeps by itself, so a test can put days
//! through it in a moment.

mod far;
mod say;

use std::collections::BTreeMap;
use std::mem;

use serde::{Deserialize, Serialize};

use super::hold::{Anchor, after};
use super::logins::headroom;
use super::verdict::stop;
use super::{
    Bar, Heartbeat, Login, NextRoom, Outlook, Release, SECOND_MS, State, Stop, Why, Window, full,
    named,
};
use crate::UtcMs;

use far::{Far, Switching};
pub use say::{End, Note, Paused, Resumed, RoomEnded, RoomGone, Say, Step, TooFar, Unread};

/// How far off, in seconds, the reset of a login that work moved to may be for the work to be
/// held for more room than none (A2). Not `--max-wait`: a longer one would hold for longer.
const RESETS_SOON: i64 = 6 * 3600;

/// How to wait. Times are in seconds.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct WaitRules {
    pub bar: Bar,
    /// `--resume-headroom`, when it is a number.
    pub headroom: Option<i64>,
    /// Between two looks.
    pub interval: i64,
    /// The furthest reset that is slept to (T5).
    pub max_wait: i64,
    /// For how long limits that cannot be read are waited for (T6).
    pub max_age: i64,
    /// For how long a switch is waited for (R1).
    pub switch_grace: i64,
    /// Begun before there is a pause (T7).
    pub armed: bool,
}

/// What one look found.
#[derive(Debug, Clone, Copy)]
pub struct Look<'a> {
    pub now: UtcMs,
    /// Every window of the logins that are judged.
    pub windows: &'a [Window],
    /// Those of them that stop this work.
    pub binding: &'a [Window],
    /// The logins that are not judged.
    pub others: &'a [Login],
    /// This work bills whatever login the machine is on.
    pub follows_login: bool,
    pub heartbeat: Option<&'a Heartbeat>,
    /// The login the machine moved to moments ago, when `windows` are still those of
    /// the one before (A3).
    pub login_ahead: Option<&'a str>,
}

impl Look<'_> {
    fn accounts(&self) -> Vec<String> {
        let mut accounts: Vec<String> = vec![];
        for window in self.windows {
            if !accounts.contains(&window.account) {
                accounts.push(window.account.clone());
            }
        }
        accounts
    }
}

/// All that it knows can be written down and read again, for the wait that goes on from it in
/// another build of this program ([`Self::going_by`]). So a field keeps its name and what it means,
/// and one that is added gets a `#[serde(default)]`: what an older build wrote has none.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Wait {
    /// Not written down: whoever goes on was asked the same, and works them out as before.
    #[serde(skip)]
    rules: WaitRules,
    /// Begun before there is a pause, and none has come yet (T7).
    armed: bool,
    held: Option<Anchor>,
    /// The model that the last look was judged by, and whether the pause held to stops only
    /// others than the one of now.
    model: Option<String>,
    is_of_others: bool,
    /// When a pause that says no time for its end began.
    undated_since: Option<UtcMs>,
    /// The pause held to was told of.
    announced: bool,
    /// So was that its window would pass by now.
    rise_said: bool,
    lag_said: bool,
    patience: Patience,
    /// When nobody answered for the first time since the last answer.
    silent_since: Option<UtcMs>,
    /// What was full at the last look.
    full: Vec<Stop>,
    /// Whether that is known: not before the first look, as of a wait that took a pause on
    /// with no answer of its own.
    knows_full: bool,
    /// The last burn of each window of each login that was seen, for when the work
    /// moves away from it.
    #[serde(with = "burns")]
    burns: BTreeMap<(String, String), f64>,
    last_look: Option<UtcMs>,
    switching: Switching,
    /// In a pause that is too long, another full window that resets sooner, and since
    /// when one is held to.
    sooner: Option<Anchor>,
    sooner_since: Option<UtcMs>,
}

/// How long to go on asking when there is no answer.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Patience {
    answered: bool,
    missed: i64,
}

impl Patience {
    pub fn answer(&mut self) {
        *self = Self {
            answered: true,
            missed: 0,
        };
    }

    /// Whether to ask again after this miss. Not at all when there never was an
    /// answer, or when the next can only be the same.
    pub fn miss(&mut self, why: Unread, rules: &WaitRules) -> bool {
        if !self.answered || why == Unread::BadToken {
            return false;
        }
        self.missed += 1;
        self.missed.saturating_mul(rules.interval) < rules.max_age
    }
}

impl Wait {
    /// `held` is the pause a gate wrote down just before (T2), if any.
    pub fn new(rules: WaitRules, held: Option<Anchor>) -> Self {
        Self {
            rules,
            armed: rules.armed,
            held,
            model: None,
            is_of_others: false,
            undated_since: None,
            announced: false,
            rise_said: false,
            lag_said: false,
            patience: Patience::default(),
            silent_since: None,
            full: vec![],
            knows_full: false,
            burns: BTreeMap::new(),
            last_look: None,
            switching: Switching::default(),
            sooner: None,
            sooner_since: None,
        }
    }

    /// The wait that was written down, as it goes on by `rules`: the same that it began with.
    #[must_use]
    pub fn going_by(self, rules: WaitRules) -> Self {
        Self { rules, ..self }
    }

    /// Pacer answered for this pause before the wait began: it takes on a pause that was waited
    /// out without one, as the agents' plugin does. A first look with no answer is then no end
    /// of it (T6). What else was full it has not heard until its own first answer: silence at the
    /// reset is then a miss as any other, not room (T4).
    pub fn answered_before(&mut self) {
        self.patience.answer();
    }

    /// The pause that it took on, while it has found out nothing itself of what is full: then
    /// whoever has its first look says what the look before that found ([`Self::seed_full`]).
    pub fn taken_on(&self) -> Option<&Anchor> {
        self.held.as_ref().filter(|_| !self.knows_full)
    }

    /// What a look before the first one would have found full: of `binding`, the windows of the
    /// held login that stop this work, by the limit of now. For a wait that goes on from another
    /// one, or from a gate: after a switch, room is judged on the full window that resets
    /// soonest (A2), and without this the first look would know only the one the pause is named
    /// after, which resets last. A look puts its own in place before anything else reads it.
    pub fn seed_full(&mut self, binding: &[Window]) {
        self.full = full(binding, self.rules.bar);
        self.knows_full = true;
    }

    /// The model that the next look is judged by. Where that is another one than before, the work
    /// has changed it: a pause that does not stop it, as `binds` says, is over at that look.
    pub fn judges_by(&mut self, model: &str, binds: impl Fn(&Stop) -> bool) {
        let before = self.model.replace(model.to_owned());
        if before.is_some_and(|before| before != model) {
            self.is_of_others = self.held.as_ref().is_some_and(|held| !binds(&held.stop));
        }
    }

    /// Limits that were read but are not judged: those of a login that was just left.
    pub fn saw(&mut self, windows: &[Window]) {
        for window in windows {
            if let Some(burn) = window.burn() {
                let key = (window.account.clone(), window.id.clone());
                self.burns.insert(key, burn);
            }
        }
    }

    /// The limits could not be read (T6).
    pub fn unread(&mut self, now: UtcMs, why: Unread) -> Step {
        let mut step = Step::default();
        // Only silence, and only towards a reset that may be slept to. Any answer
        // decides, one without limits too.
        if self.patience.answered
            && why == Unread::Silent
            && let Some(Anchor {
                stop,
                resets: Some(resets),
            }) = &self.held
        {
            let first = self.silent_since.is_none();
            let since = *self.silent_since.get_or_insert(now);
            if resets.0 - since.0 <= self.rules.max_wait * SECOND_MS {
                if now < *resets {
                    if first {
                        step.says.push(Say::SilentUntilReset);
                    }
                    return step;
                }
                // Another window that was full at the last answer may still be: held for in
                // turn, as at any look (T4, T6).
                if let Some(next) = self.still_full(stop, now) {
                    self.held = Some(Anchor::new(next, self.last_look.unwrap_or(now)));
                    step.at_once = true;
                    return step;
                }
                if self.knows_full {
                    step.end = Some(End::Unconfirmed(stop.clone()));
                    return step;
                }
                // A wait that took the pause on, and was never answered itself, cannot tell
                // whether another window is full by now (T4): no room, but a miss as any other.
            }
        }
        let first = self.patience.missed == 0;
        if !self.patience.miss(why, &self.rules) {
            step.end = Some(End::Unread(why));
        } else if first {
            step.says.push(Say::Unread(why));
        }
        step
    }

    /// The window, other than `held`, that was full at the last answer and has not
    /// reset by `now`: the one that resets last, one with no known reset after all.
    fn still_full(&self, held: &Stop, now: UtcMs) -> Option<Stop> {
        let answered = self.last_look.unwrap_or(now);
        let open: Vec<Stop> = self
            .full
            .iter()
            .filter(|stop| !stop.is(held))
            .filter(|stop| {
                stop.resets_in
                    .is_none_or(|left| after(answered, left) > now)
            })
            .cloned()
            .collect();
        named(&open)
    }

    pub fn look(&mut self, look: &Look) -> Step {
        self.patience.answer();
        self.silent_since = None;
        self.saw(look.windows);
        let mut step = Step::default();
        if let Some(login) = look.login_ahead {
            if !mem::replace(&mut self.lag_said, true) {
                step.says.push(Say::LoginMoved {
                    to: login.to_owned(),
                    was: look.accounts(),
                });
            }
            return step;
        }
        self.lag_said = false;

        let full_now = full(look.binding, self.rules.bar);
        let pause = named(&full_now);
        let full_before = mem::replace(&mut self.full, full_now);
        self.knows_full = true;
        let held = match (self.held.take(), &pause) {
            (Some(held), _) => held,
            (None, Some(stop)) => Anchor::new(stop.clone(), look.now),
            (None, None) => {
                step.end = (!self.armed).then_some(End::Room);
                return step;
            }
        };
        let Some(held) = self.follow(held, pause.as_ref(), &full_before, look, &mut step) else {
            return step;
        };
        self.hold(&held, pause.as_ref(), look, &mut step);
        self.held = Some(held);
        step
    }

    /// A look while the work waits for spare capacity (H4), whatever the limits say: it ends
    /// nothing, tells of nothing and counts for no time that a wait has an end by. The pause
    /// of a limit that stands meanwhile, if any, is what this returns. It is kept at the limit
    /// it began at (T2) until its reset comes or it falls, and through a switch, so that the
    /// first [`Self::look`] after this judges it as it would have (A2).
    pub fn aside(&mut self, look: &Look) -> Option<Anchor> {
        self.patience.answer();
        self.silent_since = None;
        self.saw(look.windows);
        // A pause has come, which is what an armed wait is for (T7).
        self.armed = false;
        // Whatever the wait said or held for before is over: it says what it finds after.
        self.switching.begin_again();
        self.last_look = Some(look.now);
        (self.sooner, self.sooner_since, self.undated_since) = (None, None, None);
        (self.announced, self.rise_said, self.lag_said) = (false, false, false);
        if look.login_ahead.is_some() {
            return self.held.clone();
        }
        let full_now = full(look.binding, self.rules.bar);
        let accounts = look.accounts();
        let is_left = |held: &Anchor| {
            let from = &held.stop.account;
            matches!(&accounts[..], [to] if !to.is_empty() && !from.is_empty() && to != from)
        };
        let before = self.held.take();
        let is_of_others = mem::take(&mut self.is_of_others);
        let before =
            before.filter(|held| !is_of_others && held.release(look.windows, look.now).is_none());
        self.held = match (before, named(&full_now)) {
            // Its login was left, and the one in use has a pause of its own.
            (Some(held), Some(stop)) if is_left(&held) => Some(Anchor::new(stop, look.now)),
            // What was full with it says how much room is asked of the new login (A2).
            (Some(held), None) if is_left(&held) => {
                self.held = Some(held);
                return self.held.clone();
            }
            (Some(held), _) => Some(held),
            (None, stop) => stop.map(|stop| Anchor::new(stop, look.now)),
        };
        self.full = full_now;
        self.knows_full = true;
        self.held.clone()
    }

    /// The pause of a limit that it holds to, for a look that could not read the limits while
    /// the work waits for spare capacity (H4).
    pub fn held(&self) -> Option<&Anchor> {
        self.held.as_ref()
    }

    /// What there is to wait for after this look: the pause before it, or the one that
    /// took its place. Nothing when it is over.
    fn follow(
        &mut self,
        held: Anchor,
        pause: Option<&Stop>,
        full_before: &[Stop],
        look: &Look,
        step: &mut Step,
    ) -> Option<Anchor> {
        let from = held.stop.account.clone();
        let moved = match &look.accounts()[..] {
            [to] if !to.is_empty() && !from.is_empty() && *to != from => Some(to.clone()),
            _ => None,
        };
        let release = held.release(look.windows, look.now);
        let is_of_others = mem::take(&mut self.is_of_others);
        if moved.is_some() || is_of_others {
            // The switch came, or the work took another model: whatever comes now is a pause of its
            // own.
            self.switching.begin_again();
            self.sooner = None;
            self.sooner_since = None;
        } else if release.is_none() {
            return Some(held);
        }
        self.undated_since = None;
        if let Some(pause) = pause {
            // Over, and the rules still say stop: that is what to wait for now (T4).
            self.announced = moved.is_some();
            self.rise_said = false;
            step.says.extend(moved.map(|to| Say::SwitchedFull {
                from,
                to,
                stop: pause.clone(),
            }));
            return Some(Anchor::new(pause.clone(), look.now));
        }
        let Some(to) = moved else {
            let label = held.stop.label.clone();
            step.end = Some(End::Resumed(match release {
                None => Resumed::OtherModel { label },
                release => resumed(held.stop, release, look.windows),
            }));
            return None;
        };
        let Some((stop, needed)) = self.short_of_room(&to, &held, full_before, look) else {
            step.end = Some(End::Resumed(Resumed::Switched { from, to }));
            return None;
        };
        // Everyone who waits would go on at once and fill it within minutes.
        self.announced = true;
        self.rise_said = true;
        step.says.push(Say::SwitchedShort {
            from,
            stop: stop.clone(),
            needed,
        });
        Some(Anchor::new(stop, look.now))
    }

    /// The window of the login `to` that has less room than the work needs (A2). It is
    /// the one that paused; of several that were full, the one that resets soonest. None of
    /// that login's is full here, so work that needs no more than that has room.
    fn short_of_room(
        &self,
        to: &str,
        held: &Anchor,
        full_before: &[Stop],
        look: &Look,
    ) -> Option<(Stop, super::Headroom)> {
        let seconds = |stop: &Stop| stop.resets_in.unwrap_or(i64::MAX);
        let held_for = held.left(look.now).unwrap_or(i64::MAX);
        let sooner = full_before.iter().filter(|stop| seconds(stop) < held_for);
        let left = sooner
            .min_by_key(|stop| seconds(stop))
            .unwrap_or(&held.stop);

        // What was read of a window that has ended says nothing of the one that is open (W7).
        let mut open = look.binding.iter().filter(|window| !window.is_due());
        let window = open.find(|window| window.is(to, &left.id))?;
        // Work that can go on soon anyway is not woken for a point or two. Held for a reset that
        // is far off, those points are left unused until then, and the wait ends with 20 where
        // the gate says go. One that nobody knows is no nearer: it ends the same way (T5).
        let resets_soon = window.resets_in.is_some_and(|left| left <= RESETS_SOON);
        if self.rules.headroom.is_none() && !resets_soon {
            return None;
        }
        let old_burn = self.burns.get(&(left.account.clone(), left.id.clone()));
        let needed = headroom(window, self.rules.headroom, old_burn.copied());
        let limit = window.limit(self.rules.bar);
        if limit - window.percent >= needed.points as f64 {
            return None;
        }
        let enough = limit - needed.points as f64;
        Some((
            stop(window, Why::Room(needed.points), enough, self.rules.bar),
            needed,
        ))
    }

    fn hold(&mut self, held: &Anchor, pause: Option<&Stop>, look: &Look, step: &mut Step) {
        let now = look.now;
        // As it reads now, where this look has it.
        let shown = pause
            .filter(|pause| pause.is(&held.stop))
            .unwrap_or(&held.stop);
        let left = held.left(now).or(shown.resets_in);
        let slept = self
            .last_look
            .is_none_or(|last| now.0 - last.0 > (self.rules.interval + 60) * SECOND_MS);
        self.last_look = Some(now);
        let heartbeat = self.switching.heartbeat(look, slept);
        let far = Far {
            held,
            shown,
            left,
            accounts: look.accounts(),
            heartbeat,
            slept,
        };
        let room = self.switching.next_room(&far, now, self.rules.max_wait);
        let held_for_room = self.switching.begin_look();

        // One that never says when it ends is slept to no longer than any other.
        let since = match left {
            Some(_) => None,
            None => Some(*self.undated_since.get_or_insert(now)),
        };
        self.undated_since = since;
        let too_long =
            since.is_some_and(|since| now.0 - since.0 >= self.rules.max_wait * SECOND_MS);
        if too_long || left.is_some_and(|left| left > self.rules.max_wait) {
            return self.far(&far, room, held_for_room, look, step);
        }

        let outlook = if far.expects_switch() {
            Outlook::Expected
        } else if room.is_some() {
            Outlook::Later
        } else if self.switching.awaits_answer(&far, now) {
            Outlook::Pending
        } else {
            Outlook::None
        };
        let note = match held.stop.why {
            Why::Room(_) => Note::ForRoom,
            Why::Limit | Why::Refused => Note::ForReset,
        };
        step.record = Some(far.paused(outlook, note));
        if !mem::replace(&mut self.announced, true) {
            step.says.push(Say::Waiting {
                stop: shown.clone(),
                left,
                room: room.map(|room| room.at),
            });
        }
        if pause.is_none()
            && !self.rise_said
            && let Some(window) = find(look.windows, &held.stop)
        {
            self.rise_said = true;
            step.says.push(Say::LimitRose {
                label: window.label.clone(),
                percent: window.percent,
                limit: window.limit(self.rules.bar),
                held: held.stop.limit,
            });
        }
    }
}

/// The burns, written down: a key of two parts is no name of a field.
mod burns {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Deserializer, Serializer};

    type Burns = BTreeMap<(String, String), f64>;

    pub(super) fn serialize<S: Serializer>(burns: &Burns, to: S) -> Result<S::Ok, S::Error> {
        // One that is no number would leave nothing to read, and says nothing.
        let burns = burns.iter().filter(|(_, burn)| burn.is_finite());
        to.collect_seq(burns.map(|((account, window), burn)| (account, window, burn)))
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Burns, D::Error> {
        let burns = Vec::<(String, String, f64)>::deserialize(from)?.into_iter();
        Ok(burns
            .map(|(account, window, burn)| ((account, window), burn))
            .collect())
    }
}

fn find<'a>(windows: &'a [Window], stop: &Stop) -> Option<&'a Window> {
    windows
        .iter()
        .find(|window| window.is(&stop.account, &stop.id))
}

fn resumed(stop: Stop, release: Option<Release>, windows: &[Window]) -> Resumed {
    let percent = find(windows, &stop).map(|window| window.percent);
    match (release, stop.why) {
        (Some(Release::Fell), Why::Room(points)) => Resumed::RoomOnNew {
            account: stop.account,
            label: stop.label,
            percent,
            points,
        },
        (Some(Release::Fell), Why::Refused) => Resumed::Accepted {
            label: stop.label,
            percent,
        },
        (Some(Release::Fell), _) => Resumed::Fell {
            label: stop.label,
            percent,
            limit: stop.limit,
        },
        _ => Resumed::Reset { label: stop.label },
    }
}

/// What a switch would do for a pause of `account` that ends in `left` seconds (A5), and
/// the room its switcher names, if any.
pub fn outlook(
    look: &Look,
    account: &str,
    left: Option<i64>,
    max_wait: i64,
) -> (Outlook, Option<NextRoom>) {
    if !look.follows_login {
        return (Outlook::None, None);
    }
    let now = look.now;
    if let Some(heartbeat) = look.heartbeat.filter(|heartbeat| heartbeat.is_fresh(now)) {
        let accounts = look.accounts();
        if heartbeat.expects_switch(&accounts) {
            return (Outlook::Expected, None);
        }
        let reset = left.map(|left| super::hold::after(now, left));
        let room = reset.and_then(|reset| heartbeat.room_before(reset, now, max_wait, None));
        let outlook = if room.is_some_and(|room| room.holds) {
            Outlook::Later
        } else if has_not_answered(heartbeat, account, &accounts) {
            Outlook::Pending
        } else {
            Outlook::None
        };
        return (outlook, room);
    }
    let room = look.others.iter().any(|login| login.state == State::Room);
    (
        if room {
            Outlook::Possible
        } else {
            Outlook::None
        },
        None,
    )
}

/// Whether the switcher is still on the login a pause is of, `account`, and has not
/// answered it (R4). A pause that names no login is of every one that is judged.
fn has_not_answered(heartbeat: &Heartbeat, account: &str, all: &[String]) -> bool {
    if account.is_empty() {
        heartbeat.has_not_answered(all)
    } else {
        heartbeat.has_not_answered(&[account])
    }
}

#[cfg(test)]
mod tests;
