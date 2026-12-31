//! `pacer status`: the verdict on file, for as many readers as like. One that is over
//! is gated again by the first of them, for all (S3 to S5).

use pacer_domain::gate::{Cap, Mismatch, Stale, Status, Wanted};

use super::file::{Entry, Locked, key};
use super::options::CapText;
use super::pacing::Pacing;
use super::words::{moment, short, utc_clock};
use super::{Exit, GO, Gate, PAUSE, UNKNOWN};

/// How often to look whether the one that gates is done, a tenth of a second apart.
const LOOKS: usize = 30;

/// For how many seconds a pause for want of spare capacity stands as it was written.
const JUST_HELD: i64 = 5;

impl Gate<'_> {
    pub fn status(&mut self) -> Result<Exit, Exit> {
        if self.asked.refresh {
            self.refresh();
        }
        let Some(entry) = self.on_file() else {
            let path = self.file.path.display();
            let line = format!("pace: no state file ({path}) — run 'gate' first.");
            return self.unknown(&line);
        };
        let stale = self.stale(Some(&entry));
        // Whatever else is wrong with it, one of another time is no answer at all. A
        // verdict for another question says more about itself than that it is over.
        let early = matches!(stale, Some(Stale::Old(_) | Stale::Undated | Stale::Future));
        if !early && let Some(refusal) = self.mismatch(&entry) {
            let line = format!("unknown: last gate was {refusal} — re-gate.");
            return self.unknown(&line);
        }
        if let Some(stale) = stale {
            let line = self.over(&stale, &entry);
            return self.unknown(&line);
        }
        match entry.recorded().status {
            Status::Go => {
                let until = entry.recorded().go_until;
                let until = until.map(|until| format!(" (until {})", utc_clock(until)));
                self.out(&format!("go{}", until.unwrap_or_default()));
                Ok(GO)
            }
            Status::Paused => {
                let note = match self.pacing {
                    Pacing::Gate => self.what_to_do(&entry),
                    Pacing::Informed => entry.text("note").to_owned(),
                };
                self.out(&format!("paused: {note}"));
                Ok(PAUSE)
            }
            Status::Unknown => self.unknown("unknown"),
        }
    }

    fn unknown(&mut self, line: &str) -> Result<Exit, Exit> {
        self.out(line);
        Ok(UNKNOWN)
    }

    /// The verdict that answers this caller: that of the model it names, or the latest.
    pub fn on_file(&mut self) -> Option<Entry> {
        let contents = self.file.read()?;
        let model = self.asked.model.clone().filter(|model| !model.is_empty());
        let Some(model) = model else {
            return Some(contents.latest());
        };
        // What was looked up in place of `auto` is not what was asked for.
        let auto = model == "auto";
        let account = self.settings.account.clone();
        let mine = key(&model, auto, &account);
        let entries = contents.entries();
        let exact = entries.iter().find(|(key, _)| *key == mine);
        let exact = exact.map(|(_, entry)| entry.clone());
        if exact.is_some() && self.stale(exact.as_ref()).is_none() {
            return exact;
        }
        // One that was gated by another name of this model answers too (S4), but none
        // that this caller would refuse: it would stand in the way of gating its own
        // again.
        let mut same: Vec<Entry> = vec![];
        if !auto && model != "all" {
            for (key, entry) in entries {
                let theirs = entry.is_auto() || entry.text("accountFlag") != account;
                if key != mine && !theirs && self.mismatch(&entry).is_none() {
                    same.push(entry);
                }
            }
        }
        let now = self.io.now();
        same.sort_by_key(|entry| entry.recorded().age(now).unwrap_or(i64::MAX));
        let fresh = same
            .iter()
            .position(|entry| self.stale(Some(entry)).is_none());
        if let Some(fresh) = fresh {
            return Some(same.swap_remove(fresh));
        }
        let old = same.into_iter().next();
        exact.or(old).or_else(|| Some(contents.latest()))
    }

    fn stale(&mut self, entry: Option<&Entry>) -> Option<Stale> {
        let Some(entry) = entry else {
            return Some(Stale::Missing);
        };
        let now = self.io.now();
        let recorded = entry.recorded();
        let follows = recorded.follows_login;
        let login = follows.then(|| self.known.default_login(now)).flatten();
        let login = login.as_ref().map(|login| login.account.as_str());
        let stale = recorded.stale(now, self.asked.max_age, login);
        // Only a verdict of such work asks whether there is spare, so nobody else pays for it
        // (H7). The pause of a limit is one whether there is some or not.
        let is_go = recorded.status == Status::Go;
        let of_spare = is_go && entry.is_for_spare() || recorded.for_spare;
        // What a gate knew that held a moment ago, as that the limits are not of the new login
        // yet (A3), is not looked for again.
        let is_new = recorded.for_spare && recorded.age(now).is_some_and(|age| age < JUST_HELD);
        if stale.is_some() || !of_spare || is_new {
            return stale;
        }
        self.spare_has_changed(!is_go)
            .then_some(Stale::SpareChanged)
    }

    /// What makes it another question than this caller's, in words.
    fn mismatch(&mut self, entry: &Entry) -> Option<String> {
        let auto = self.asked.model.as_deref() == Some("auto");
        // Both leave it to the session what it runs, so nothing has to be looked up.
        let both_auto = auto && entry.is_auto();
        if auto && !both_auto {
            self.find_model();
        }
        let asked = &self.asked;
        let model = self.settings.model.as_str();
        let says_model = asked.model.is_some() && !both_auto && !model.is_empty();
        let recorded = entry.recorded();
        let of_model = match recorded.model.as_str() {
            "" | "all" => "every model",
            model => model,
        };
        let account = self.settings.account.as_str();
        let differs = recorded.mismatch(&Wanted {
            model: says_model.then_some(model),
            margin: asked.margin,
            cap: asked.cap.as_ref().map(CapText::recorded),
            account: Some(account),
        })?;
        Some(match differs {
            Mismatch::Model => format!("for '{of_model}', not '{model}'"),
            Mismatch::Margin => format!(
                "with margin {}, not {}",
                recorded.margin, self.settings.margin
            ),
            Mismatch::Cap => {
                let theirs = entry.cap();
                let theirs = match recorded.cap {
                    Cap::Safe => theirs,
                    _ => format!("{theirs}%"),
                };
                let mine = self.settings.cap.text();
                let mine = mine.map_or("safe".to_owned(), |cap| format!("{cap}%"));
                format!("with cap {theirs}, not {mine}")
            }
            Mismatch::Account => {
                let theirs = match recorded.account_flag.as_str() {
                    "" => "this session's account".to_owned(),
                    account => format!("account '{account}'"),
                };
                format!("for {theirs}, not '{account}'")
            }
        })
    }

    /// Why it is no answer any more.
    fn over(&self, stale: &Stale, entry: &Entry) -> String {
        let why = match stale {
            Stale::Missing => "there is no verdict — treat as unknown and re-gate".to_owned(),
            Stale::Undated => {
                "the verdict has no readable time — treat as unknown and re-gate".to_owned()
            }
            Stale::Future => "the verdict is dated in the future (the clock was set back?) — \
                 treat as unknown and re-gate"
                .to_owned(),
            Stale::Old(age) => format!(
                "last gated {}m ago (max {}s) — treat as unknown and re-gate",
                age / 60,
                entry.recorded().max_age(self.asked.max_age)
            ),
            Stale::Expired => format!(
                "the {} pause has expired — that window reset since; re-gate",
                paused_window(entry)
            ),
            Stale::Spent(until) => format!(
                "the go verdict ran out at {} — at the burn it was gated on, a window it binds \
                 is at its limit by now; re-gate",
                utc_clock(*until)
            ),
            Stale::SpareChanged => {
                let now = match entry.waits_for_spare() {
                    true => "this work waits for no spare capacity any more",
                    false => "there is no spare capacity on another login now",
                };
                format!("{now}; re-gate")
            }
            Stale::LoginMoved(to) => {
                let of = entry.text("account").split(',');
                let of: Vec<_> = of.filter(|id| !id.is_empty()).map(short).collect();
                let of = if of.is_empty() {
                    String::new()
                } else {
                    format!(" (it was gated for {})", of.join(", "))
                };
                format!(
                    "the login moved to {} since this verdict was gated{of}; re-gate",
                    short(to)
                )
            }
        };
        format!("stale: {why}.")
    }

    /// A pause on file, for an agent that sees no numbers.
    fn what_to_do(&self, entry: &Entry) -> String {
        if entry.waits_for_spare() {
            return format!("checkpoint and wait — {}", entry.text("note"));
        }
        let resets_in = entry.number("resetsInSeconds");
        let beyond = resets_in.is_some_and(|seconds| seconds > self.asked.max_wait);
        // A wait that gave up wrote this down: the reset is further off than it sleeps.
        let stop = beyond || entry.text("note").starts_with("manual:");
        let resets = moment(entry.text("updatedAt")).zip(resets_in);
        let left = resets.map(|(written, seconds)| {
            let left = written.0 + seconds * 1000 - self.io.now().0;
            left.max(0).div_euclid(1000) + i64::from(left.max(0) % 1000 > 0)
        });
        let clock = self.clock().after(left);
        match entry.text("switch") {
            "expected" => "checkpoint and wait — the account switcher is moving to a login with \
                           room"
                .to_owned(),
            "pending" => "checkpoint and wait — the account switcher has not answered this limit \
                          yet"
            .to_owned(),
            "later" => "checkpoint and wait — the account switcher expects another login in the \
                        rotation to have room before this one resets"
                .to_owned(),
            "possible" if stop => format!(
                "checkpoint and stop — the limit resets {clock}; another login has room, and a \
                 switch to it ends the pause"
            ),
            "possible" => format!(
                "checkpoint and wait — another login has room; a switch to it, or the reset \
                 ({clock}), ends the pause"
            ),
            _ if stop => format!("checkpoint and stop — the limit resets {clock}"),
            _ => format!("checkpoint and wait for the reset ({clock})"),
        }
    }

    /// Gates again when the verdict is over, unless another reader is at it: then that
    /// one's answer does for both.
    fn refresh(&mut self) {
        let before = self.on_file();
        let Some(stale) = self.stale(before.as_ref()) else {
            return;
        };
        // With its own settings it would be the same wrong answer to this caller, and
        // with this caller's it would be taken from whoever it is for.
        if let Some(entry) = &before
            && self.mismatch(entry).is_some()
        {
            return;
        }
        let why = why(&stale, before.as_ref());
        let mut lock = self.file.lock();
        for look in 0..=LOOKS {
            let locked = lock.acquire();
            if locked == Locked::Impossible {
                // Nowhere to put a lock is nowhere to put a verdict either.
                return;
            }
            let mine = locked == Locked::Mine;
            if !mine {
                if look == LOOKS {
                    return;
                }
                self.io.sleep(0.1);
            }
            if self.is_fresh() {
                if !mine {
                    self.err(&format!("pace: {why} — another reader re-gated it."));
                }
                return;
            }
            if mine {
                self.gate_again(before.as_ref(), &stale);
                if self.is_fresh() {
                    self.err(&format!("pace: {why} — re-gated."));
                }
                return;
            }
        }
    }

    fn is_fresh(&mut self) -> bool {
        let entry = self.on_file();
        self.stale(entry.as_ref()).is_none()
    }

    fn gate_again(&mut self, before: Option<&Entry>, stale: &Stale) {
        match before {
            Some(entry) => {
                self.settings.inherit(entry, None);
            }
            None => self.settings.default_model(&self.asked, self.env),
        }
        self.find_model();
        (self.has_lock, self.muted) = (true, true);
        // After a switch a pause is over when whoever waits it out calls it room (A2). A bare gate
        // would write its own go over the pause that they hold, and end that too.
        let is_moved = matches!(stale, Stale::LoginMoved(_));
        let held = is_moved.then(|| self.held_on_file()).flatten();
        // What it comes to is on file now, or there is none.
        let _ = self.gate(held);
        (self.has_lock, self.muted) = (false, false);
    }
}

fn paused_window(entry: &Entry) -> &str {
    match entry.text("tripWindow") {
        "" => "window",
        window => window,
    }
}

fn why(stale: &Stale, entry: Option<&Entry>) -> String {
    match stale {
        Stale::Missing => "no verdict yet".to_owned(),
        Stale::Undated => "the verdict has no readable time".to_owned(),
        Stale::Future => "the verdict is dated in the future".to_owned(),
        Stale::Old(age) if *age < 60 => format!("the verdict was {age}s old"),
        Stale::Old(age) => format!("the verdict was {}m old", age / 60),
        Stale::Expired => format!(
            "the {} pause had expired",
            entry.map_or("window", paused_window)
        ),
        Stale::Spent(until) => format!("the go verdict ran out at {}", utc_clock(*until)),
        Stale::LoginMoved(to) => format!("the login moved to {}", short(to)),
        Stale::SpareChanged => {
            let waited = entry.is_some_and(Entry::waits_for_spare);
            let now = if waited { "is over" } else { "began" };
            format!("a wait for spare capacity {now}")
        }
    }
}
