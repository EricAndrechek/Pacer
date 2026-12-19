//! `pacer wait`: out of a pause, up to one, or through the next (T1 to T8). What it
//! decides at each look is `pacer_domain::gate::Wait`; here is what it reads, says and
//! writes down.

use pacer_domain::UtcMs;
use pacer_domain::gate::{
    Anchor, End, Headroom, Note, Outlook, Patience, Paused, ROOM_HOLD_DAYS, Resumed, RoomEnded,
    RoomGone, Say, Status, Step, Stop, TooFar, Unread, Wait, WaitRules, Why, pause, watches,
};

use super::file::Entry;
use super::known::{Trouble, unread_word};
use super::pacing::Pacing;
use super::say::Prospect;
use super::sight::Sight;
use super::words::{human, number, percent, short, shorts, stamp};
use super::{Exit, GO, Gate, PAUSE, TOO_FAR, exit_of};

impl Gate<'_> {
    pub fn wait(&mut self) -> Result<Exit, Exit> {
        let before = self.on_file();
        if let Some(entry) = &before {
            let taken = self.settings.inherit(entry, Some(&self.asked));
            self.find_model();
            if !taken.is_empty() {
                let taken = taken.join(", ");
                self.progress(&format!("pace: waiting by the gate's settings ({taken})."));
            }
        }
        let rules = WaitRules {
            bar: self.settings.bar(),
            headroom: self.settings.headroom.fixed(),
            interval: self.asked.interval.unwrap_or(15),
            max_wait: self.asked.max_wait,
            max_age: self.asked.max_age,
            switch_grace: self.asked.switch_grace,
            armed: self.asked.through_next_pause,
        };
        if self.asked.until_pause {
            return self.until_pause(&rules);
        }
        let held = before.and_then(|entry| self.pause_on_file(&entry));
        self.until_over(Wait::new(rules, held), rules.interval)
    }

    fn until_over(&mut self, mut wait: Wait, interval: i64) -> Result<Exit, Exit> {
        let mut last = None;
        loop {
            let step = match self.read() {
                Err(trouble) => {
                    let step = wait.unread(self.io.now(), trouble.kind);
                    self.tell_all(&step, last.as_ref());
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
                    self.check_window(&sight, true)?;
                    wait.saw(&sight.windows);
                    let sight = self.catch_up_with_login(sight);
                    let ahead = self.login_ahead_of_wait(&sight);
                    let step = wait.look(&sight.look(ahead.as_deref()));
                    self.tell_all(&step, Some(&sight));
                    if let Some(paused) = &step.record {
                        self.record_wait(&sight, paused);
                    }
                    if let Some(end) = &step.end {
                        return Ok(self.ended(&sight, end));
                    }
                    last = Some(sight);
                    step
                }
            };
            let reset = step.record.and_then(|paused| paused.left);
            let reset = reset.map(|left| UtcMs(self.io.now().0 + left * 1000));
            self.rest(interval, reset);
        }
    }

    /// Exits when a pause begins, so that whoever runs it can stop in time.
    fn until_pause(&mut self, rules: &WaitRules) -> Result<Exit, Exit> {
        let started = self.io.now();
        let mut patience = Patience::default();
        loop {
            match self.read() {
                Err(trouble) => {
                    if !patience.miss(trouble.kind, rules) {
                        self.tell(&trouble);
                        return Err(exit_of(&trouble));
                    }
                }
                Ok(sight) => {
                    patience.answer();
                    self.check_window(&sight, true)?;
                    let sight = self.catch_up_with_login(sight);
                    // The pause of a login just left is not this session's, and nobody has
                    // read the new one yet.
                    let ahead = self.login_ahead_of_wait(&sight).is_some();
                    let stop = pause(&sight.binding, rules.bar).filter(|_| !ahead);
                    if let Some(stop) = stop {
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
        let known = &mut *self.known;
        self.io.rest(seconds, or_at, &mut || known.has_news());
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
        let id = entry.text("tripIdentity");
        let limit: f64 = entry.bare("tripLimit")?.parse().ok()?;
        let used: f64 = entry.bare("usedPercent")?.parse().ok()?;
        let settings = &self.settings;
        let same = recorded.cap == settings.cap.recorded()
            && recorded.margin == settings.margin
            && entry.number("eta").unwrap_or(0) == settings.eta
            && entry.quoted("window").unwrap_or("all") == settings.window;
        let label = match entry.text("tripWindow") {
            "" => id,
            label => label,
        };
        if recorded.status != Status::Paused || id.is_empty() || !same {
            return None;
        }
        if !watches(&settings.window, label, id) || !settings.model().is_bound_by(model_of(id)) {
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
        let resets = recorded.written.zip(recorded.resets_in);
        let from_safe = settings.cap.value().is_none_or(|cap| limit < cap);
        Some(Anchor {
            resets: resets.map(|(written, seconds)| UtcMs(written.0 + seconds * 1000)),
            stop: Stop {
                account: entry.text("tripAccount").to_owned(),
                id: id.to_owned(),
                label: label.to_owned(),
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
        };
        format!("{}{why}", sooner.unwrap_or_default())
    }
}

/// The model a window counts, from its id on file: `kind|model|`.
fn model_of(id: &str) -> &str {
    id.split('|').nth(1).unwrap_or_default()
}

impl super::say::Told<'_> {
    /// For an agent that sees no numbers.
    fn on_the_way(&self, say: &Say) -> Option<String> {
        Some(match say {
            Say::LoginMoved { .. } => "the login switched — waiting for Pacer's data to follow it \
                 before judging the new login…"
                .to_owned(),
            Say::SwitchedFull { .. } => {
                "switched login, but the new one is at its limit too — still waiting.".to_owned()
            }
            Say::SwitchedShort { stop, .. } => format!(
                "switched login, but the new one is short of room — still waiting, for more room \
                 or its reset ({}).",
                self.clock.after(stop.resets_in)
            ),
            Say::Waiting { left, room, .. } => {
                let clock = self.clock.after(*left);
                let room = room.map(|at| self.room(at));
                let room = room.unwrap_or("a switch to a login with room".to_owned());
                format!("paused — waiting for room: {room}, or the reset ({clock})…")
            }
            Say::WaitingForSwitch { .. } => "paused — waiting for the account switcher to move to \
                 a login with room…"
                .to_owned(),
            Say::WaitingForRoom { left, at, .. } => format!(
                "paused — {}, before this login's reset ({}); waiting for the switch…",
                self.room(*at),
                self.clock.after(*left)
            ),
            Say::WaitingForSooner { left, sooner, .. } => format!(
                "paused — the limit resets {}, beyond --max-wait; another window at its limit \
                 resets {}. Holding until then…",
                self.clock.after(*left),
                self.clock.after(sooner.resets_in)
            ),
            Say::LimitRose { .. } | Say::Unread(_) | Say::SilentUntilReset => return None,
        })
    }

    fn on_the_way_in_numbers(&self, say: &Say, asked: &super::Options) -> Option<String> {
        Some(match say {
            Say::LoginMoved { to, was } => format!(
                "the login moved to {} and Pacer's data still says {} — waiting for it to follow \
                 before judging the new login…",
                short(to),
                shorts(was)
            ),
            Say::SwitchedFull { from, to, stop } => format!(
                "account switched ({} → {}), but {}.",
                short(from),
                short(to),
                self.reason(stop)
            ),
            Say::SwitchedShort { from, stop, needed } => format!(
                "account switched ({} → {}), but {}{} — holding for more room or its reset in \
                 ~{} ({}).",
                short(from),
                short(&stop.account),
                self.reason(stop),
                runway(needed),
                human(stop.resets_in),
                self.clock.after(stop.resets_in)
            ),
            Say::Waiting { stop, left, room } => {
                let room = room.map(|at| format!("{}; waiting for the switch, or ", self.room(at)));
                format!(
                    "{} — {}~{} for reset ({})…",
                    self.reason(stop),
                    room.unwrap_or("waiting ".to_owned()),
                    human(*left),
                    self.clock.after(*left)
                )
            }
            Say::LimitRose {
                label,
                percent: used,
                limit,
                held,
            } => format!(
                "{label} at {}% would pass the limit now ({}%), but it paused at {}% — holding \
                 until that window resets or falls below it.",
                percent(*used),
                number(*limit),
                number(*held)
            ),
            Say::WaitingForSwitch { stop, left } => format!(
                "{} — the account switcher has a login with room; waiting up to {} for the switch \
                 (the window itself resets {})…",
                self.reason(stop),
                human(asked.switch_grace),
                self.clock.after(*left)
            ),
            Say::WaitingForRoom {
                stop,
                left,
                at,
                within,
            } => format!(
                "{} — {}; waiting up to {} for the switch (the window itself resets {})…",
                self.reason(stop),
                self.room(*at),
                human(*within),
                self.clock.after(*left)
            ),
            Say::WaitingForSooner { stop, left, sooner } => format!(
                "{} and resets in {} — beyond max-wait. {} is at its limit too and resets in {}: \
                 holding until then ({})…",
                self.reason(stop),
                human(*left),
                self.name_of(sooner),
                human(sooner.resets_in),
                self.clock.after(sooner.resets_in)
            ),
            Say::Unread(_) | Say::SilentUntilReset => return None,
        })
    }
}

/// Where the points a new login needs come from: 20 minutes of work at a burn.
fn runway(needed: &Headroom) -> String {
    let Some((burn, from_old)) = needed.burn else {
        return String::new();
    };
    let whose = if from_old { "the old login's " } else { "" };
    format!(" (20m at {whose}{burn:.0}%/h)")
}
