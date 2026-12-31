//! `pacer wait`: out of a pause, up to one, or through the next (T1 to T8). What it
//! decides at each look is `pacer_domain::gate::Wait`; here is what it reads, says and
//! writes down.

use pacer_domain::UtcMs;
use pacer_domain::gate::{
    Anchor, Counts, End, Note, Outlook, Patience, Paused, ROOM_HOLD_DAYS, Resumed, RoomEnded,
    RoomGone, Say, Status, Step, Stop, TooFar, Unread, Wait, WaitRules, Why, Window, pause,
    watches,
};

mod told;

use super::file::{Entry, key};
use super::known::{Trouble, unread_word};
use super::pacing::Pacing;
use super::say::{Prospect, answer_wait};
use super::sight::Sight;
use super::spare::Held;
use super::words::{human, moment, number, percent, short, stamp};
use super::{Exit, GO, Gate, NO_PACER, PAUSE, TOO_FAR, exit_of};
use crate::reports;

/// How far a time that somebody else's clock gave may be ahead of this one's.
const ANSWER_AHEAD_MS: i64 = 60_000;

/// How many seconds a wait of work that needs spare capacity rests between two looks at the most,
/// whatever its `--interval` and whatever it waits for now: nothing tells it of news from a switcher.
const LOOK_FOR_SPARE: i64 = 60;

/// From when the login file shows a switch until whoever made it says so.
const SAID_WITHIN_MS: i64 = 2 * 60_000;

/// Whether `stop` is of the login that the computer left, and may count for this session for a
/// moment more only (W2): that login refused a request that was on its way, or nobody has said
/// yet which login it is now or whether the sessions went along. How far off its reset is says
/// nothing then (T5).
fn is_in_doubt(sight: &Sight, stop: &Stop) -> bool {
    let session = &sight.session;
    let was_left = &session.may_still_bill;
    let is_new = |since: UtcMs| (0..SAID_WITHIN_MS).contains(&(sight.now.0 - since.0));
    (was_left.is_empty() || was_left.contains(&stop.account))
        && (session.refused.is_some() || session.may_still_bill_since.is_some_and(is_new))
}

impl Gate<'_> {
    pub fn wait(&mut self) -> Result<Exit, Exit> {
        let before = self.accepted_on_file();
        if let Some(entry) = &before {
            let taken = self.settings.inherit(entry, Some(&self.asked));
            self.find_model();
            if !taken.is_empty() {
                let taken = taken.join(", ");
                self.progress(&format!("pace: waiting by the gate's settings ({taken})."));
            }
        }
        let rules = self.wait_rules();
        if self.asked.until_pause {
            return self.until_pause(&rules);
        }
        let held = before.and_then(|entry| self.pause_on_file(&entry));
        // The gate found the window that it paused for, so that is no typo (W5). It can
        // have ended before this looks, and with nothing read since it is not among the
        // limits: the computer slept between the two.
        let window = &self.settings.window;
        let found = held.as_ref();
        let found = found.is_some_and(|held| watches(window, &held.stop.label, &held.stop.id));
        let mut wait = Wait::new(rules, held);
        if self.answered_before() {
            wait.answered_before();
        }
        self.until_over(wait, rules.interval, found)
    }

    /// Whoever started this wait says that Pacer answered for the pause before, when
    /// (`PACE_WAIT_ANSWERED`, in milliseconds since 1970): the agents' plugin, which hands on a
    /// pause it waited out with no process. Not a time to come, as by a clock that was set back.
    fn answered_before(&self) -> bool {
        let at = self.env.get("PACE_WAIT_ANSWERED");
        let at = at.and_then(|at| at.parse::<i64>().ok());
        at.is_some_and(|at| at > 0 && at <= self.io.now().0 + ANSWER_AHEAD_MS)
    }

    fn wait_rules(&self) -> WaitRules {
        WaitRules {
            bar: self.settings.bar(),
            headroom: self.settings.headroom.fixed(),
            interval: self.asked.interval.unwrap_or(15),
            max_wait: self.asked.max_wait,
            max_age: self.asked.max_age,
            switch_grace: self.asked.switch_grace,
            armed: self.asked.through_next_pause,
        }
    }

    /// The pause on file that `gate --hold` judges, where its wait would hold it (T2). So does
    /// `status` after a switch (S3).
    pub(super) fn held_on_file(&mut self) -> Option<Anchor> {
        let entry = self.accepted_on_file()?;
        self.pause_on_file(&entry)
    }

    /// `gate --hold`: one look of the wait that holds `held`, for the agents' plugin, which
    /// waits a pause out with no process (`core/docs/gate.md`, "A wait with no process"). A
    /// bare gate judges by the limit of now, which rises as soon as everyone stops: room is
    /// only what this wait calls room, and the pause that stands is written down as the wait
    /// writes it, at the limit it began at.
    pub(super) fn hold(&mut self, held: Anchor, sight: &Sight) -> Result<Exit, Exit> {
        let ahead = self.login_ahead_of_wait(sight);
        // Whatever became of the limit: it is held on to beneath (H4).
        if let Some(waits) = self.waits_for_spare(Some(sight), ahead.is_some()) {
            let mut wait = self.wait_of(held, sight);
            let beneath = wait.aside(&sight.look(ahead.as_deref()));
            self.say_held(Some(sight), &waits, beneath.as_ref());
            return Ok(PAUSE);
        }
        // The login moved, and nothing of the new one is read yet (A3). A wait judges nothing
        // until it is: this pause has no answer, and is for a wait to take on.
        if ahead.is_some() {
            self.out(
                "pace: the login changed, and Pacer has no limits of the new one yet. Proceeding \
                 ungated.",
            );
            return Err(NO_PACER);
        }
        let mut wait = self.wait_of(held.clone(), sight);
        let mut step = wait.look(&sight.look(None));
        match step.end.take() {
            Some(End::Room) => return Ok(self.held_no_more(sight, None)),
            Some(End::Resumed(resumed)) => {
                let (note, _) = self.resumed(sight, &resumed);
                return Ok(self.held_no_more(sight, Some(note)));
            }
            // How far off its reset is, is for whoever waits to judge.
            Some(End::TooFar(far)) => step.record = Some(far.paused),
            Some(End::Unconfirmed(_) | End::Unread(_)) | None => {}
        }
        let paused = step.record.take().unwrap_or_else(|| Paused {
            left: held.left(sight.now),
            stop: held.stop,
            outlook: Outlook::None,
            note: Note::ForReset,
        });
        self.record_wait(sight, &paused);
        let is_it = |window: &&Window| window.is(&paused.stop.account, &paused.stop.id);
        let read = sight.binding.iter().find(is_it);
        let shown = Stop {
            resets_in: paused.left,
            percent: read.map_or(paused.stop.percent, |window| window.percent),
            ..paused.stop.clone()
        };
        let prospect = Prospect {
            outlook: paused.outlook,
            room: None,
        };
        let line = self.told(sight).pause(&shown, prospect);
        self.out(&line);
        // Why it holds, where the limit rose since (T2) or the login moved to one that is full.
        step.says.retain(|say| !matches!(say, Say::Waiting { .. }));
        self.tell_all(&step, Some(sight));
        Ok(PAUSE)
    }

    /// The wait that holds `held`, as it would have looked before `sight`.
    fn wait_of(&self, held: Anchor, sight: &Sight) -> Wait {
        let rules = WaitRules {
            armed: false,
            ..self.wait_rules()
        };
        let mut wait = Wait::new(rules, Some(held));
        self.look_back(&mut wait, sight);
        wait
    }

    /// Before the first look of a wait that took its pause from the file: what the look before
    /// it had full, as the wait that held the pause until then looked. After a switch, room is
    /// judged on the one of them that resets soonest (A2), not on the one that the pause is named
    /// after, and the file names no other. The login that was left is still among the limits, so
    /// it need not.
    fn look_back(&self, wait: &mut Wait, sight: &Sight) {
        let Some(held) = wait.taken_on() else {
            return;
        };
        let before = sight.all.windows.iter();
        let before = before.filter(|window| window.account == held.stop.account);
        let before: Vec<Window> = before
            .filter(|window| self.binds(window))
            .cloned()
            .collect();
        // How fast each login filled, the one that was left too (A2).
        wait.saw(&sight.all.windows);
        wait.seed_full(&before);
    }

    fn held_no_more(&mut self, sight: &Sight, note: Option<String>) -> Exit {
        let until = self.record_go(sight, note);
        let line = self.told(sight).go(until);
        self.out(&line);
        GO
    }

    /// What the gate before this was asked. One that named an account nobody knows was
    /// refused: a typo there is none of a wait that names nothing.
    fn accepted_on_file(&mut self) -> Option<Entry> {
        let entry = self.on_file()?;
        if !entry.was_refused() {
            return Some(entry);
        }
        let now = self.io.now();
        let before = self.file.read()?.entries().into_iter();
        let before = before.map(|(_, entry)| entry);
        before
            .filter(|entry| !entry.was_refused())
            .min_by_key(|entry| entry.recorded().age(now).unwrap_or(i64::MAX))
    }

    fn until_over(&mut self, mut wait: Wait, interval: i64, found: bool) -> Result<Exit, Exit> {
        let mut last: Option<Sight> = None;
        // For spare capacity (H4): at the last look, and at any.
        let (mut is_held, mut was_held) = (false, false);
        let mut is_checked = found;
        // How often in a row it looked again for the request that tells its model (W4).
        let mut looks = 0;
        loop {
            if self.is_orphaned() {
                return Err(self.orphaned());
            }
            let read = self.read();
            if let Some(waits) = self.waits_for_spare(read.as_ref().ok(), false) {
                if !std::mem::replace(&mut is_held, true) {
                    self.say_waits(&waits);
                }
                was_held = true;
                self.rest_for_spare(&mut wait, read.ok(), &waits, &mut last, None);
                continue;
            }
            let step = match read {
                Err(trouble) => {
                    is_held = false;
                    let step = wait.unread(self.io.now(), trouble.kind);
                    self.tell_all(&step, last.as_ref());
                    if let Some(end) = &step.end {
                        reports::pause_ended(end);
                    }
                    match step.end {
                        Some(End::Unconfirmed(stop)) => {
                            self.record_unknown(
                                last.as_ref(),
                                &format!(
                                    "{} reset was due and Pacer was not answering",
                                    stop.label
                                ),
                            );
                            let line = match self.pacing {
                                Pacing::Gate => {
                                    "the limit has reset and Pacer is not answering".to_owned()
                                }
                                Pacing::Informed => format!(
                                    "reset — the {} window was due to roll over and Pacer is not \
                                     answering to confirm it",
                                    stop.label
                                ),
                            };
                            self.out(&format!("pace: {line}. Resume.{}", self.rearm()));
                            return Ok(GO);
                        }
                        Some(_) => return Err(self.give_up(last.as_ref(), &trouble)),
                        None => step,
                    }
                }
                Ok(sight) => {
                    if !std::mem::replace(&mut is_checked, true) {
                        self.check_window(&sight, true)?;
                    }
                    wait.saw(&sight.windows);
                    let sight = self.catch_up(sight, false);
                    let ahead = self.login_ahead_of_wait(&sight);
                    // There is spare for the login that the machine moved to, and what is
                    // read is still of the one before (A3).
                    if ahead.is_some()
                        && let Some(waits) = self.waits_for_spare(Some(&sight), true)
                    {
                        if !std::mem::replace(&mut is_held, true) {
                            self.say_waits(&waits);
                        }
                        was_held = true;
                        self.rest_for_spare(&mut wait, Some(sight), &waits, &mut last, ahead);
                        continue;
                    }
                    is_held = false;
                    let before = wait.clone();
                    if ahead.is_none() {
                        was_held |= self.take_on(&mut wait, &sight);
                        self.look_back(&mut wait, &sight);
                    }
                    let mut step = wait.look(&sight.look(ahead.as_deref()));
                    if let Some(End::TooFar(far)) = &step.end
                        && is_in_doubt(&sight, &far.paused.stop)
                    {
                        step.record = Some(far.paused.clone());
                        step.end = None;
                    }
                    let held = wait.held().map(|held| &held.stop);
                    let is_news = step.end.is_some() || held.is_some() && before.held().is_none();
                    if is_news && self.awaits_request(&sight, held, &mut looks) {
                        wait = before;
                        wait.answered_before();
                        continue;
                    }
                    self.tell_all(&step, Some(&sight));
                    if let Some(paused) = &step.record {
                        self.record_wait(&sight, paused);
                    }
                    if let Some(end) = &step.end {
                        reports::pause_ended(end);
                        // Room, and no limit had to end for it.
                        if was_held && *end == End::Room {
                            let why = match self.listed {
                                Some(true) => "there is spare capacity on another login again",
                                _ => "work in this folder waits for no spare capacity any more",
                            };
                            self.out(&format!("pace: {why}. Resume.{}", self.rearm()));
                        }
                        return Ok(self.ended(&sight, end));
                    }
                    last = Some(sight);
                    step
                }
            };
            if step.at_once {
                continue;
            }
            // From the moment that was looked at: the time since can have taken it past the
            // reset, and then there is no resting before the next look.
            let left = step.record.and_then(|paused| paused.left);
            let looked = last.as_ref().map(|sight| sight.now);
            let reset = left.zip(looked).map(|(left, UtcMs(looked))| {
                UtcMs(looked.saturating_add(left.saturating_mul(1000)))
            });
            self.rest(interval, reset);
        }
    }

    /// One that is armed takes on the pause that a gate wrote down before this look, also where it
    /// found none itself: whoever obeyed that gate stopped, and nothing else may wake them. Whether
    /// that one was for spare capacity.
    fn take_on(&self, wait: &mut Wait, sight: &Sight) -> bool {
        if !wait.is_armed() {
            return false;
        }
        let settings = &self.settings;
        let mine = key(&settings.model, settings.auto, &settings.account);
        let entries = self.file.read().map(|contents| contents.entries());
        let mut entries = entries.into_iter().flatten();
        let entry = entries
            .find(|(key, _)| *key == mine)
            .map(|(_, entry)| entry);
        // To the second: one of this second can be newer than what this look read.
        let is_before = |entry: &Entry| entry.recorded().age(sight.now).is_some_and(|age| age > 0);
        let Some(entry) = entry.filter(is_before) else {
            return false;
        };
        let held = self.pause_on_file(&entry);
        let for_spare = entry.waits_for_spare();
        if held.is_some() || for_spare {
            wait.take_on(held);
        }
        for_spare
    }

    fn say_waits(&mut self, waits: &Held) {
        let what = waits.what(self.clock());
        self.progress(&format!("pace: {what}. Holding until then."));
    }

    /// One look of a wait for spare capacity (H4). It ends by that alone: not by a time that
    /// was given or expected, not by a reset, a switch or a silence. What the limits say is
    /// kept for when it is over.
    fn rest_for_spare(
        &mut self,
        wait: &mut Wait,
        read: Option<Sight>,
        waits: &Held,
        last: &mut Option<Sight>,
        ahead: Option<String>,
    ) {
        let beneath = match &read {
            Some(sight) => {
                let ahead = ahead.or_else(|| self.login_ahead_of_wait(sight));
                wait.aside(&sight.look(ahead.as_deref()))
            }
            None => wait.held().cloned(),
        };
        self.record_held(read.as_ref(), waits, beneath.as_ref());
        if read.is_some() {
            *last = read;
        }
        self.rest(self.asked.interval.unwrap_or(15), None);
    }

    /// Exits when a pause begins, so that whoever runs it can stop in time.
    fn until_pause(&mut self, rules: &WaitRules) -> Result<Exit, Exit> {
        let started = self.io.now();
        let mut patience = Patience::default();
        let (mut is_first, mut looks) = (true, 0);
        loop {
            if self.is_orphaned() {
                return Err(self.orphaned());
            }
            let read = self.read();
            if let Some(waits) = self.waits_for_spare(read.as_ref().ok(), false) {
                let sight = read.ok();
                let stop = sight.as_ref().and_then(|it| {
                    let stop = pause(&it.binding, rules.bar)?;
                    Some(Anchor::new(stop, it.now))
                });
                self.say_held(sight.as_ref(), &waits, stop.as_ref());
                return Ok(PAUSE);
            }
            match read {
                Err(trouble) => {
                    if !patience.miss(trouble.kind, rules) {
                        self.tell(&trouble);
                        return Err(exit_of(&trouble));
                    }
                }
                Ok(sight) => {
                    patience.answer();
                    if std::mem::take(&mut is_first) {
                        self.check_window(&sight, true)?;
                    }
                    let sight = self.catch_up(sight, false);
                    // The pause of a login just left is not this session's, and nobody has
                    // read the new one yet.
                    let ahead = self.login_ahead_of_wait(&sight).is_some();
                    if ahead && let Some(waits) = self.waits_for_spare(Some(&sight), true) {
                        self.say_held(Some(&sight), &waits, None);
                        return Ok(PAUSE);
                    }
                    let stop = pause(&sight.binding, rules.bar).filter(|_| !ahead);
                    if let Some(stop) = stop {
                        if self.awaits_request(&sight, Some(&stop), &mut looks) {
                            continue;
                        }
                        self.say_pause(&sight, &stop);
                        return Ok(PAUSE);
                    }
                    if self.io.now().0 - started.0 >= rules.max_wait * 1000 {
                        self.out(&format!(
                            "pace: room through {} of watching, no pause (--max-wait). Re-arm \
                             `pacer wait --until-pause` in the background while the work goes on.",
                            human(rules.max_wait)
                        ));
                        return Ok(GO);
                    }
                }
            }
            self.rest(rules.interval, None);
        }
    }

    fn rest(&mut self, seconds: i64, or_at: Option<UtcMs>) {
        let seconds = match self.listed {
            Some(true) => seconds.min(LOOK_FOR_SPARE),
            _ => seconds,
        };
        let known = &mut *self.known;
        known.let_go();
        self.io.rest(seconds, or_at, known);
    }

    fn give_up(&mut self, last: Option<&Sight>, trouble: &Trouble) -> Exit {
        let note = format!("Pacer unreadable while waiting ({})", trouble.name());
        self.record_unknown(last, &note);
        self.tell(trouble);
        if trouble.kind == Unread::Silent && !self.asked.through_next_pause {
            self.out("pace: cannot gate; proceeding ungated.");
        }
        exit_of(trouble)
    }

    /// The pause a gate wrote down, if this wait would judge it the same way (T2).
    fn pause_on_file(&self, entry: &Entry) -> Option<Anchor> {
        let recorded = entry.recorded();
        let written = recorded.written.zip(recorded.resets_in);
        // While it waits for spare capacity, the limit that stands meanwhile (H4).
        let [window, id, account, percent, limit, resets] = match recorded.for_spare {
            false => [
                entry.text("tripWindow"),
                entry.text("tripIdentity"),
                entry.text("tripAccount"),
                entry.bare("usedPercent")?,
                entry.bare("tripLimit")?,
                "",
            ],
            true => [
                entry.text("heldWindow"),
                entry.text("heldIdentity"),
                entry.text("heldAccount"),
                entry.bare("heldPercent")?,
                entry.bare("heldLimit")?,
                entry.text("heldResetsAt"),
            ],
        };
        let resets = match recorded.for_spare {
            false => written.map(|(written, seconds)| UtcMs(written.0 + seconds * 1000)),
            true => moment(resets),
        };
        let limit: f64 = limit.parse().ok()?;
        let used: f64 = percent.parse().ok()?;
        let settings = &self.settings;
        let same = recorded.cap == settings.cap.recorded()
            && recorded.margin == settings.margin
            && entry.number("eta").unwrap_or(0) == settings.eta
            && entry.quoted("window").unwrap_or("all") == settings.window;
        let label = match window {
            "" => id,
            label => label,
        };
        if recorded.status != Status::Paused || id.is_empty() || !same {
            return None;
        }
        // The gate that wrote it knew whom the window binds, also when its id has no more than
        // a number. Where the model is looked up each look says whether it still does (W4).
        let counts = Counts::of(model_of(id));
        let binds = entry.text("model") == settings.model || settings.model().is_bound_by(&counts);
        if !watches(&settings.window, label, id) || !(binds || settings.auto) {
            return None;
        }
        let why = if used >= limit {
            Why::Limit
        } else if settings.eta > 0 {
            // For a limit that was coming, which only the Mac app can tell.
            return None;
        } else {
            Why::Refused
        };
        let from_safe = settings.cap.value().is_none_or(|cap| limit < cap);
        Some(Anchor {
            resets,
            stop: Stop {
                account: account.to_owned(),
                id: id.to_owned(),
                label: label.to_owned(),
                counts,
                percent: used,
                resets_in: None,
                why,
                limit,
                safe: limit as i64 + if from_safe { settings.margin } else { 0 },
                from_safe,
                others_undated: false,
            },
        })
    }

    fn record_wait(&mut self, sight: &Sight, paused: &Paused) {
        let left = human(paused.left);
        let told = self.told(sight);
        let reason = told.reason(&paused.stop);
        let note = match &paused.note {
            Note::ForReset => format!("waiting for {} reset (~{left})", paused.stop.label),
            Note::ForRoom => format!("waiting for room: {reason}; resets in ~{left}"),
            Note::ForSwitch => {
                format!("waiting for a login switch: {reason}; resets in ~{left}")
            }
            Note::ForAnswer => {
                format!("waiting for the account switcher to answer: {reason}; resets in ~{left}")
            }
            Note::ForNextRoom(at) => format!(
                "waiting for the account switcher's next room ({}): {reason}; resets in ~{left}",
                stamp(*at)
            ),
            Note::ForSooner { stop, left: until } => format!(
                "holding until {} resets (~{}): {reason}; resets in ~{left}",
                told.name_of(stop),
                human(*until)
            ),
            Note::TooFar => format!(
                "manual: {} resets in {left} (> max-wait {}) — checkpoint & stop",
                paused.stop.label,
                human(self.asked.max_wait)
            ),
        };
        self.record_pause(sight, &paused.stop, paused.left, paused.outlook, &note);
    }

    // What it says on the way.

    fn tell_all(&mut self, step: &Step, sight: Option<&Sight>) {
        for say in &step.says {
            let line = match say {
                Say::Unread(why) => Some(format!(
                    "Pacer stopped answering ({}) — holding the pause, not resuming.",
                    unread_word(*why)
                )),
                Say::SilentUntilReset => Some(
                    "Pacer stopped answering (off) — holding the pause until its reset, not \
                     resuming."
                        .to_owned(),
                ),
                say => sight.and_then(|sight| match self.pacing {
                    Pacing::Gate => self.told(sight).on_the_way(say),
                    Pacing::Informed => self.told(sight).on_the_way_in_numbers(say, &self.asked),
                }),
            };
            if let Some(line) = line {
                self.progress(&format!("pace: {line}"));
            }
        }
    }

    /// Only what ends a wait is for someone who armed it and went back to work.
    fn progress(&mut self, line: &str) {
        if !self.asked.through_next_pause && !self.asked.until_pause {
            self.out(line);
        }
    }

    fn rearm(&self) -> &'static str {
        if self.asked.through_next_pause {
            " Re-arm `pacer wait --through-next-pause` in the background."
        } else {
            ""
        }
    }

    // How it ends.

    fn ended(&mut self, sight: &Sight, end: &End) -> Exit {
        match end {
            End::Room => {
                let note = format!("headroom restored ({})", self.told(sight).summary());
                self.record_go(sight, Some(note));
                GO
            }
            End::Resumed(resumed) => {
                let (note, line) = self.resumed(sight, resumed);
                self.record_go(sight, Some(note));
                self.out(&format!("pace: {line}. Resume.{}", self.rearm()));
                GO
            }
            End::TooFar(far) => {
                self.record_wait(sight, &far.paused);
                self.too_far(sight, far);
                TOO_FAR
            }
            // Those come when there is nothing to look at.
            End::Unconfirmed(_) | End::Unread(_) => GO,
        }
    }

    /// For the file, and for whoever waits: why the room came back matters, as a reset
    /// is the same window and a switch is another one.
    fn resumed(&self, sight: &Sight, resumed: &Resumed) -> (String, String) {
        let summary = self.told(sight).summary();
        let gate_only = self.pacing == Pacing::Gate;
        let at = |used: &Option<f64>| used.map_or("?".to_owned(), percent);
        match resumed {
            Resumed::Switched { from, to } => (
                format!("account switched — headroom on {} ({summary})", short(to)),
                if gate_only {
                    "room is back — switched to a login with room".to_owned()
                } else {
                    format!(
                        "account switched ({} → {}) — headroom on the new login ({summary})",
                        short(from),
                        short(to)
                    )
                },
            ),
            Resumed::Reset { label } => (
                format!("reset — {label} rolled over ({summary})"),
                if gate_only {
                    "room is back — the limit reset".to_owned()
                } else {
                    format!("reset — the {label} window rolled over; headroom restored ({summary})")
                },
            ),
            Resumed::RoomOnNew {
                account,
                label,
                percent,
                points,
            } => (
                format!(
                    "room on {} — {label} at {}% ({summary})",
                    short(account),
                    at(percent)
                ),
                if gate_only {
                    "room is back on the new login".to_owned()
                } else {
                    format!(
                        "room on the new login — {label} at {}%, at least {points} points below \
                         its limit ({summary})",
                        at(percent)
                    )
                },
            ),
            Resumed::Fell {
                label,
                percent,
                limit,
            } => {
                let fell = format!("below the {}% it paused at ({summary})", number(*limit));
                (
                    format!("{label} fell to {}%, {fell}", at(percent)),
                    if gate_only {
                        "room is back".to_owned()
                    } else {
                        format!("usage fell — {label} at {}%, {fell}", at(percent))
                    },
                )
            }
            Resumed::NotOurs { label } => {
                let why = self.told(sight).model_note();
                (
                    format!("{label} does not count for this work ({summary})"),
                    format!("the limit that this wait was for does not count for this work{why}"),
                )
            }
            Resumed::Accepted { label, percent } => {
                let line = format!(
                    "requests over {label} go through again, at {}% ({summary})",
                    at(percent)
                );
                let told = if gate_only {
                    "room is back".to_owned()
                } else {
                    line.clone()
                };
                (line, told)
            }
        }
    }

    fn too_far(&mut self, sight: &Sight, far: &TooFar) {
        let left = far.paused.left;
        let told = self.told(sight);
        let clock = self.clock();
        let resets = clock.after(left);
        let reason = told.reason(&far.stop);
        let gate_only = self.pacing == Pacing::Gate;
        let prospect = Prospect {
            outlook: far.paused.outlook,
            room: far.next_room,
        };
        // Sooner than the reset, so that is the time to tell.
        if let Some(at) = far.room_too_far {
            let (room, next) = (told.room(at), clock.at(at));
            let line = if gate_only {
                format!(
                    "pace: {room}, sooner than this login's reset ({resets}), but later than a \
                     wait holds for ({ROOM_HOLD_DAYS} days). Checkpoint and stop; tell the user \
                     when room is back ({next})."
                )
            } else {
                let off = ((at.0 - clock.now.0) as f64 / 1000.0).round() as i64;
                format!(
                    "pace: {reason} and resets in {}; {room}, in {} — beyond the {ROOM_HOLD_DAYS} \
                     days a wait holds for. Checkpoint and stop; resume after {next}.",
                    human(left),
                    human(off)
                )
            };
            let others = told.others(prospect, false);
            self.out(&line);
            return self.others_of(others);
        }
        let ended = far.room_ended.map(|ended| self.room_ended(ended));
        let ended = ended.unwrap_or_default();
        let missed = if far.no_switch {
            let grace = human(self.asked.switch_grace);
            format!(" The account switcher did not switch within {grace}.")
        } else {
            String::new()
        };
        let line = match (left, gate_only) {
            (None, _) => {
                let max_wait = human(self.asked.max_wait);
                let what = if gate_only {
                    "a limit is reached, and nothing says when it resets".to_owned()
                } else {
                    format!("{reason}, and nothing says when it resets")
                };
                format!(
                    "pace: {what}. No room in {max_wait} of waiting (--max-wait). Checkpoint and \
                     stop; tell the user.{ended}{missed}"
                )
            }
            (Some(_), true) => {
                let room = if far.paused.outlook == Outlook::Possible {
                    " Another login has room: a switch to it would end the pause."
                } else {
                    ""
                };
                format!(
                    "pace: the limit resets {resets}, beyond --max-wait. Checkpoint and stop; \
                     tell the user when it resets.{room}{ended}{missed}"
                )
            }
            (Some(_), false) => format!(
                "pace: {reason} and resets in {} — beyond max-wait. Checkpoint and stop; resume \
                 after {resets}.{ended}{missed}",
                human(left)
            ),
        };
        let others = told.others(prospect, true);
        self.out(&line);
        self.others_of(others);
    }

    fn others_of(&mut self, line: Option<String>) {
        if let Some(line) = line.filter(|_| self.pacing == Pacing::Informed) {
            self.progress(&line);
        }
    }

    /// Why a wait for the switcher's next room was for nothing (R2).
    fn room_ended(&self, ended: RoomEnded) -> String {
        let clock = self.clock();
        let sooner = ended.other_free_in.map(|left| {
            let at = clock.after(left);
            format!(" Another login's limit resets sooner, {at}.")
        });
        let why = match ended.why {
            RoomGone::SwitcherStopped => {
                " The account switcher stopped answering, so no switch is coming.".to_owned()
            }
            // What it did not do is said after this.
            RoomGone::NoSwitch => String::new(),
            RoomGone::NotUsed(at) => format!(
                " The account switcher expected room by {} and did not switch.",
                clock.at(at)
            ),
            RoomGone::NotHolding => " The account switcher is no longer holding for another \
                 login's room, so no switch is coming."
                .to_owned(),
            RoomGone::NotExpected => {
                " The account switcher no longer expects room before this login's reset.".to_owned()
            }
            RoomGone::NotAnswered => format!(
                " The account switcher did not answer this limit within {}.",
                answer_wait()
            ),
        };
        format!("{}{why}", sooner.unwrap_or_default())
    }
}

/// The model a window counts, from its id on file: `kind|model|`.
fn model_of(id: &str) -> &str {
    id.split('|').nth(1).unwrap_or_default()
}
