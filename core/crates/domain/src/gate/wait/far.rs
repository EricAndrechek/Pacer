//! A pause that is longer than a wait sleeps: what it still holds for (T5, R1, R2, R4).

use std::cmp::Reverse;

use serde::{Deserialize, Serialize};

use super::super::hold::Anchor;
use super::super::switcher::{FRESH_MS, ROOM_GRACE_MS};
use super::super::{Heartbeat, MINUTE_MS, NextRoom, Outlook, SECOND_MS, State, Stop};
use super::say::RoomGone;
use super::{
    End, Look, Note, Paused, RoomEnded, Say, Step, TooFar, Wait, has_not_answered, outlook,
};
use crate::UtcMs;

/// What this wait knows of a switcher, from look to look. Written down with it ([`Wait`]).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Switching {
    /// Since when a switch is expected at any moment.
    grace_since: Option<UtcMs>,
    /// The next room it last held for.
    room_held: Option<UtcMs>,
    /// The one it last said so of.
    room_said: Option<UtcMs>,
    /// That room once it was due, and since when. Kept whatever the switcher says
    /// later: one that writes its next room as about now again and again would hold
    /// the wait for days.
    room_due: Option<(UtcMs, UtcMs)>,
    /// When any room of this pause was due first. A switcher that names a due room and
    /// a later one in turn would get a fresh grace each time.
    first_due: Option<UtcMs>,
    /// Since when the room it holds for is gone from the heartbeat. A switcher leaves
    /// out a login it could not read for one round.
    lapse_since: Option<UtcMs>,
    /// When it was first found on this login without an answer to its limit. Kept
    /// through a sleep and whatever it says later: one that never answers would get a
    /// fresh while after each, and hold the wait for ever (R4).
    unanswered_since: Option<UtcMs>,
    /// The wait said that it holds for that answer.
    answer_said: bool,
    last_fresh: Option<Heartbeat>,
    /// Since when no heartbeat was fresh. After the computer slept, a wait looks before
    /// the switcher has written again.
    stale_since: Option<UtcMs>,
    /// What the last look held for.
    for_switch: bool,
    for_room: bool,
}

impl Switching {
    /// The login changed: what was held for is over.
    pub(super) fn begin_again(&mut self) {
        *self = Self {
            last_fresh: self.last_fresh.take(),
            stale_since: self.stale_since,
            for_switch: self.for_switch,
            for_room: self.for_room,
            ..Self::default()
        };
    }

    /// The heartbeat to go by: a fresh one, or for a few minutes the last there was, if
    /// the wait holds for that switcher (R3). `slept` starts the minutes again.
    pub(super) fn heartbeat(&mut self, look: &Look, slept: bool) -> Option<Heartbeat> {
        let now = look.now;
        if !look.follows_login {
            return None;
        }
        if let Some(fresh) = look.heartbeat.filter(|heartbeat| heartbeat.is_fresh(now)) {
            self.stale_since = None;
            self.last_fresh = Some(fresh.clone());
            return self.last_fresh.clone();
        }
        if !self.for_switch || self.last_fresh.is_none() {
            self.stale_since = None;
            return None;
        }
        let since = started(&mut self.stale_since, now, slept);
        self.last_fresh
            .clone()
            .filter(|_| now.0 - since.0 < FRESH_MS)
    }

    pub(super) fn next_room(&self, far: &Far, now: UtcMs, max_wait: i64) -> Option<NextRoom> {
        let since = self.room_due.map(|(_, since)| since);
        far.next_room(now, max_wait, since.or(far.due_since(now)))
    }

    /// Whether the switcher has still not answered this pause, and may yet (R4). One that
    /// held for a room in it has answered: what it says after that is for R2.
    pub(super) fn awaits_answer(&mut self, far: &Far, now: UtcMs) -> bool {
        if self.room_held.is_some() || !far.has_not_answered() {
            return false;
        }
        let since = *self.unanswered_since.get_or_insert(now);
        now.0 - since.0 < ROOM_GRACE_MS
    }

    /// Whether the last look held for a next room.
    pub(super) fn begin_look(&mut self) -> bool {
        self.for_switch = false;
        std::mem::take(&mut self.for_room)
    }
}

/// When something began, which is now if it has not yet or has to begin again.
fn started(since: &mut Option<UtcMs>, now: UtcMs, again: bool) -> UtcMs {
    match since {
        Some(since) if !again => *since,
        _ => *since.insert(now),
    }
}

/// A pause at one look.
pub(super) struct Far<'a> {
    pub held: &'a Anchor,
    pub shown: &'a Stop,
    pub left: Option<i64>,
    pub accounts: Vec<String>,
    pub heartbeat: Option<Heartbeat>,
    /// The computer, or this program, stood still since the last look.
    pub slept: bool,
}

impl Far<'_> {
    pub(super) fn paused(&self, outlook: Outlook, note: Note) -> Paused {
        Paused {
            stop: self.held.stop.clone(),
            left: self.left,
            outlook,
            note,
        }
    }

    pub(super) fn expects_switch(&self) -> bool {
        let account = &self.held.stop.account;
        self.heartbeat.as_ref().is_some_and(|heartbeat| {
            if account.is_empty() {
                heartbeat.expects_switch(&self.accounts)
            } else {
                heartbeat.expects_switch(std::slice::from_ref(account))
            }
        })
    }

    fn has_not_answered(&self) -> bool {
        let heartbeat = self.heartbeat.as_ref();
        heartbeat.is_some_and(|heartbeat| {
            has_not_answered(heartbeat, &self.held.stop.account, &self.accounts)
        })
    }

    fn has_left(&self) -> bool {
        let heartbeat = self.heartbeat.as_ref();
        heartbeat.is_some_and(|heartbeat| heartbeat.has_left(&self.accounts))
    }

    fn due_since(&self, now: UtcMs) -> Option<UtcMs> {
        self.heartbeat.as_ref()?.due_since(now)
    }

    fn next_room(&self, now: UtcMs, max_wait: i64, since: Option<UtcMs>) -> Option<NextRoom> {
        let reset = super::super::hold::after(now, self.left?);
        let heartbeat = self.heartbeat.as_ref()?;
        heartbeat.room_before(reset, now, max_wait, since)
    }
}

impl Wait {
    pub(super) fn far(
        &mut self,
        far: &Far,
        room: Option<NextRoom>,
        held_for_room: bool,
        look: &Look,
        step: &mut Step,
    ) {
        if self.hold_for_switch(far, look.now, step) {
            return;
        }
        let (room, hold) = self.room_to_hold_for(far, room, held_for_room, look.now);
        if let Some(record) = hold {
            self.switching.for_switch = true;
            self.switching.for_room = true;
            if let Some(at) = record {
                self.hold_for_room(far, at, look.now, step);
            }
            let at = self.switching.room_held.unwrap_or(look.now);
            step.record = Some(far.paused(Outlook::Later, Note::ForNextRoom(at)));
            return;
        }
        if self.hold_for_answer(far, look.now, step) {
            return;
        }
        if far.left.is_none() || !self.hold_for_sooner(far, look, step) {
            step.end = Some(End::TooFar(Box::new(self.too_far(far, room, look))));
        }
    }

    /// A running switcher has a login with room: the switch is moments away (R1).
    fn hold_for_switch(&mut self, far: &Far, now: UtcMs, step: &mut Step) -> bool {
        let switching = &mut self.switching;
        // One that it says it made, and that the readings do not show yet, is still to
        // come: its target is the login it is on, so it no longer counts as one. Moving
        // is also how it may answer a limit it had not seen.
        let waited = switching.grace_since.is_some()
            || switching.room_held.is_some()
            || switching.unanswered_since.is_some();
        if !far.expects_switch() && !(waited && far.has_left()) {
            switching.grace_since = None;
            return false;
        }
        let since = *switching.grace_since.get_or_insert(now);
        if now.0 - since.0 >= self.rules.switch_grace * SECOND_MS {
            return false;
        }
        switching.for_switch = true;
        switching.lapse_since = None;
        step.record = Some(far.paused(Outlook::Expected, Note::ForSwitch));
        if !std::mem::replace(&mut self.announced, true) {
            step.says.push(Say::WaitingForSwitch {
                stop: far.shown.clone(),
                left: far.left,
            });
        }
        true
    }

    /// Whether to hold for the switcher's next room (R2), and the room as it stands
    /// after that. `Some(None)` holds for the room before, which the heartbeat does not
    /// have any more, for a few minutes: one round without it is not the end of hours.
    fn room_to_hold_for(
        &mut self,
        far: &Far,
        mut room: Option<NextRoom>,
        held_before: bool,
        now: UtcMs,
    ) -> (Option<NextRoom>, Option<Option<UtcMs>>) {
        let switching = &mut self.switching;
        // A switcher that had room and did not move has a reason that Pacer does not
        // know. It names about now as its next room all the while.
        if switching.grace_since.is_some() {
            return (room, None);
        }
        let due_now = far.due_since(now);
        let named = far
            .heartbeat
            .as_ref()
            .and_then(|heartbeat| heartbeat.next_room);
        let ran_out = |since: UtcMs| now.0 - since.0 >= ROOM_GRACE_MS;
        // Due before, and now named for later.
        let moved_later = switching.room_due.is_some() && named.is_some() && due_now.is_none();
        let used_up = !moved_later && switching.room_due.is_some_and(|(_, since)| ran_out(since));
        let holds = |room: Option<NextRoom>| room.filter(|room| room.holds).map(|room| room.at);

        let mut hold = if moved_later { None } else { holds(room) };
        let lapsed = switching.lapse_since.is_some() || (held_before && !used_up);
        if hold.is_none() && far.heartbeat.is_some() && switching.room_held.is_some() && lapsed {
            let since = started(&mut switching.lapse_since, now, far.slept);
            if now.0 - since.0 < FRESH_MS {
                return (room, Some(None));
            }
            switching.lapse_since = None;
            if moved_later && !switching.first_due.is_some_and(ran_out) {
                // A new room, with its own time once it is due.
                switching.room_due = None;
                room = far.next_room(now, self.rules.max_wait, due_now);
                hold = holds(room);
            }
        }
        (room, hold.map(Some))
    }

    fn hold_for_room(&mut self, far: &Far, at: UtcMs, now: UtcMs, step: &mut Step) {
        let switching = &mut self.switching;
        let was_due = switching.room_due.is_some();
        if !was_due && let Some(since) = far.due_since(now) {
            switching.room_due = Some((at, since));
            switching.first_due.get_or_insert(since);
        }
        switching.room_held = Some(at);
        switching.lapse_since = None;
        // Worked out from a reset's seconds each time, it moves by one either way.
        let moved = |said: UtcMs| !was_due && (at.0 - said.0).abs() >= MINUTE_MS;
        if switching.room_said.is_none_or(moved) {
            let since = switching.room_due.map_or(at, |(_, since)| since);
            let within = since.0 + ROOM_GRACE_MS - now.0;
            step.says.push(Say::WaitingForRoom {
                stop: far.shown.clone(),
                left: far.left,
                at,
                within: (within as f64 / SECOND_MS as f64).round() as i64,
            });
            switching.room_said = Some(at);
            self.announced = true;
        }
    }

    /// The switcher is still on this login and neither holds nor has a login to move to:
    /// it has not seen this limit yet, which Pacer read first. It has a while to switch,
    /// or to hold for its next room (R4).
    fn hold_for_answer(&mut self, far: &Far, now: UtcMs, step: &mut Step) -> bool {
        let switching = &mut self.switching;
        if !switching.awaits_answer(far, now) {
            return false;
        }
        // Its heartbeat may lapse for a round, as for a switch.
        switching.for_switch = true;
        step.record = Some(far.paused(Outlook::Pending, Note::ForAnswer));
        if !std::mem::replace(&mut switching.answer_said, true) {
            let since = switching.unanswered_since.unwrap_or(now);
            let within = since.0 + ROOM_GRACE_MS - now.0;
            step.says.push(Say::WaitingForAnswer {
                stop: far.shown.clone(),
                left: far.left,
                within: (within as f64 / SECOND_MS as f64).round() as i64,
            });
        }
        true
    }

    /// Another full window resets soon enough to sleep to. That does not end this
    /// pause, but the login may be switched by then, or turn out to be the other of two
    /// (W2).
    fn hold_for_sooner(&mut self, far: &Far, look: &Look, step: &mut Step) -> bool {
        let now = look.now;
        let over = |held: &Anchor| {
            !far.accounts.contains(&held.stop.account) || held.release(look.windows, now).is_some()
        };
        self.sooner = self.sooner.take().filter(|held| !over(held));
        if self.sooner.is_none() {
            let since = self.sooner_since.unwrap_or(now);
            let longest = since.0 - now.0 + self.rules.max_wait * SECOND_MS;
            let full = self.full.iter().filter(|stop| {
                let soon = |seconds: i64| seconds.saturating_mul(SECOND_MS) <= longest;
                stop.resets_in.is_some_and(soon) && !stop.is(&far.held.stop)
            });
            if let Some(next) = full.min_by_key(|stop| Reverse(stop.resets_in)) {
                self.sooner = Some(Anchor::new(next.clone(), now));
                self.sooner_since = Some(since);
                step.says.push(Say::WaitingForSooner {
                    stop: far.shown.clone(),
                    left: far.left,
                    sooner: next.clone(),
                });
            }
        }
        let Some(sooner) = &self.sooner else {
            return false;
        };
        let note = Note::ForSooner {
            stop: sooner.stop.clone(),
            left: sooner.left(now),
        };
        step.record = Some(far.paused(Outlook::None, note));
        true
    }

    fn too_far(&self, far: &Far, room: Option<NextRoom>, look: &Look) -> TooFar {
        let switching = &self.switching;
        let no_switch = switching.grace_since.is_some();
        let account = &far.held.stop.account;
        let (found, next_room) = outlook(look, account, far.left, self.rules.max_wait);
        let outlook = match found {
            // It did not hold for it above, so it must not say that it does.
            Outlook::Later | Outlook::Pending => Outlook::None,
            // The switcher still lists the login it did not move to. A person can.
            Outlook::Expected if no_switch => {
                if look.others.iter().any(|login| login.state == State::Room) {
                    Outlook::Possible
                } else {
                    Outlook::None
                }
            }
            found => found,
        };
        let waited_for_none = !no_switch && switching.room_due.is_none();
        let room_too_far = room.filter(|room| waited_for_none && !room.holds);
        let free = look
            .others
            .iter()
            .filter(|login| login.state == State::Spent);
        let free = free.filter_map(|login| login.free_in).min();
        // Still on this login with no answer, or gone without one.
        let unanswered = switching.unanswered_since.is_some()
            && far
                .heartbeat
                .as_ref()
                .is_none_or(|_| far.has_not_answered());
        let ended = switching.room_held.is_some() || unanswered;
        let room_ended = ended.then(|| RoomEnded {
            other_free_in: free.filter(|free| far.left.is_none_or(|left| *free < left)),
            why: self.why_no_room(far, look.now),
        });
        TooFar {
            stop: far.shown.clone(),
            paused: far.paused(outlook, Note::TooFar),
            room_too_far: room_too_far.map(|room| room.at),
            room_ended,
            no_switch,
            next_room,
        }
    }

    fn why_no_room(&self, far: &Far, now: UtcMs) -> RoomGone {
        let switching = &self.switching;
        let Some(heartbeat) = &far.heartbeat else {
            return RoomGone::SwitcherStopped;
        };
        if switching.grace_since.is_some() {
            return RoomGone::NoSwitch;
        }
        match switching.room_due {
            Some((at, since)) if now.0 >= since.0 + ROOM_GRACE_MS => RoomGone::NotUsed(at),
            // It never held for a room: what ended was the wait for its answer.
            _ if switching.room_held.is_none() => RoomGone::NotAnswered,
            _ if !heartbeat.holding => RoomGone::NotHolding,
            _ => RoomGone::NotExpected,
        }
    }
}
