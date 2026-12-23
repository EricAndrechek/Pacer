//! What is still to be sent and what was, in one file. A command may change it too, when
//! somebody turns a switch, so whoever changes it holds a lock for that moment and nobody
//! keeps a copy.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use pacer_domain::{Day, UtcMs, Zone};
use serde::{Deserialize, Serialize};

use crate::consent::Consent;
use crate::crash::Crash;
use crate::daily::Event;
use crate::feedback::Feedback;
use crate::file::write_whole;
use crate::id::{self, Random};
use crate::notes::{self, Note};
use crate::posthog::Told;
use crate::problem::Noticed;
use crate::problem::Problem;
use crate::tally::Tally;
use crate::words::ClaudeModel;

const FILE: &str = "state.json";
const LOCK: &str = "state.lock";

/// Of each in a day, counted in UTC as on the Mac (`TelemetryBudget`). Problems have no
/// number: each kind is told once, and there are seven.
const MOST_CRASHES: u32 = 10;
const MOST_EVENTS: u32 = 100;
/// As many models as the Mac app (`UnpricedModelReport.capacity`) remembers.
const MOST_UNPRICED: usize = 100;
/// More than the Mac app's five: on a computer with many agents each can say something.
const MOST_FEEDBACK: usize = 20;

/// Nobody wants to know after this long.
const TOO_OLD_MS: i64 = 7 * DAY_MS;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// From one message about how Pacer is used to the next. A little less than a day, or it
/// would come later every day and leave one out in the end.
const BETWEEN_MS: i64 = 20 * 60 * 60 * 1000;

const FIRST_PAUSE_MS: i64 = 5 * 60 * 1000;
const LONGEST_PAUSE_MS: i64 = 60 * 60 * 1000;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// When a daemon that sends ran for the first time.
    pub since: Option<UtcMs>,
    /// Who sends: random, made for this alone, and another after usage data was off. With
    /// the store's own id or the machine's, what is sent could be told to be of the same
    /// person as a file that they give to somebody else.
    pub id: Option<String>,
    /// See [`crate::notes::take`].
    pub taken: u64,
    today: Today,
    /// The last day each kind of problem was told.
    told: BTreeMap<String, Day>,
    /// The models whose missing price was told, each only once, however long ago. Kept
    /// across restarts: a model that still has no price is not worth a second message.
    unpriced: BTreeSet<ClaudeModel>,
    pub tally: Tally,
    last: Option<Last>,
    pub waiting: Vec<Waiting>,
    sentry: Pause,
    posthog: Pause,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Today {
    day: Option<Day>,
    crashes: u32,
    events: u32,
    #[serde(default)]
    feedback: usize,
}

/// The last message about how Pacer is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Last {
    day: Day,
    at: UtcMs,
}

/// A message, with the id it has however often it is sent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Waiting {
    pub id: String,
    pub at: UtcMs,
    pub message: Message,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Message {
    Crash(Crash),
    Problem(Noticed),
    Feedback(Feedback),
    Usage(Vec<Told>),
}

impl Message {
    fn is_of_usage(&self) -> bool {
        matches!(self, Self::Usage(_))
    }

    fn may_be_sent(&self, consent: Consent) -> bool {
        match self {
            Self::Crash(_) | Self::Problem(_) | Self::Feedback(_) => consent.crashes,
            Self::Usage(_) => consent.usage,
        }
    }
}

/// Until when a server is left alone, and for how long after the next time.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Pause {
    until: Option<UtcMs>,
    length: i64,
}

impl Pause {
    fn is_over(&self, now: UtcMs) -> bool {
        // A clock that was set back must not make it last for years.
        let is_over = |until: UtcMs| !(now.0..now.0 + DAY_MS).contains(&until.0) || until <= now;
        self.until.is_none_or(is_over)
    }

    /// Before anything is sent: whoever is ended while it is under way must not send it
    /// again and again.
    fn begin(&mut self, now: UtcMs) {
        self.length = (self.length * 2).clamp(FIRST_PAUSE_MS, LONGEST_PAUSE_MS);
        self.until = Some(UtcMs(now.0 + self.length));
    }

    fn at_least(&mut self, now: UtcMs, time: Duration) {
        let asked = i64::try_from(time.as_millis()).unwrap_or(DAY_MS);
        let asked = UtcMs(now.0 + asked.min(DAY_MS - 1));
        self.until = self.until.max(Some(asked));
    }
}

/// What a server said to a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// It has it, or does not want it and never will.
    Settled,
    /// Not now, and perhaps it says for how long.
    Later(Option<Duration>),
}

impl State {
    /// What a switch that is off leaves nothing of.
    pub fn forget(&mut self, consent: Consent) {
        self.waiting.retain(|it| it.message.may_be_sent(consent));
        if !consent.crashes {
            self.told.clear();
            self.unpriced.clear();
            self.tally.crashes = 0;
        }
        if !consent.usage {
            self.tally = Tally {
                crashes: self.tally.crashes,
                ..Tally::default()
            };
            self.last = None;
            self.id = None;
        }
        if consent.is_none() {
            *self = Self {
                taken: self.taken,
                today: self.today,
                ..Self::default()
            };
        }
    }

    /// Whether [`State::forget`] has something to do.
    pub fn has_more_than(&self, consent: Consent) -> bool {
        let mut less = self.clone();
        less.forget(consent);
        less != *self
    }

    pub fn note(&mut self, note: Note, consent: Consent, now: UtcMs, random: Random) {
        match note {
            Note::Crash(crash) if consent.crashes => {
                self.tally.crashes += 1;
                if self.today(now).crashes < MOST_CRASHES {
                    self.today(now).crashes += 1;
                    self.wait(crash.at, Message::Crash(crash), random);
                }
            }
            Note::Problem(Noticed {
                at,
                version,
                problem: Problem::UnpricedModel { model },
            }) if consent.crashes => {
                // Once for each model, not once a day for all of them.
                if self.unpriced.len() < MOST_UNPRICED && self.unpriced.insert(model.clone()) {
                    let problem = Problem::UnpricedModel { model };
                    let noticed = Noticed {
                        at,
                        version,
                        problem,
                    };
                    self.wait(at, Message::Problem(noticed), random);
                }
            }
            Note::Problem(noticed) if consent.crashes => {
                let key = noticed.problem.key().to_owned();
                let today = Zone::utc().day_of(now);
                if self.told.insert(key, today) != Some(today) {
                    self.wait(noticed.at, Message::Problem(noticed), random);
                }
            }
            Note::Feedback(said) if consent.crashes => {
                if self.takes_feedback(0, now) {
                    self.today(now).feedback += 1;
                    self.wait(said.at, Message::Feedback(said), random);
                }
            }
            Note::Ran(ran) if consent.usage => self.tally.ran(&ran),
            Note::Pause(end) if consent.usage => {
                *self.tally.pauses.entry(end).or_default() += 1;
            }
            _ => {}
        }
    }

    /// Whether what somebody says now will be sent, behind `noted` that nobody took yet.
    pub fn takes_feedback(&self, noted: usize, now: UtcMs) -> bool {
        let is_today = self.today.day == Some(Zone::utc().day_of(now));
        let taken = if is_today { self.today.feedback } else { 0 };
        taken + noted < MOST_FEEDBACK
    }

    fn today(&mut self, now: UtcMs) -> &mut Today {
        let day = Some(Zone::utc().day_of(now));
        if self.today.day != day {
            self.today = Today {
                day,
                ..Today::default()
            };
        }
        &mut self.today
    }

    fn wait(&mut self, at: UtcMs, message: Message, random: Random) {
        // Without a random number there is no id, and without one nothing can be sent.
        if let Some(id) = id::new(random) {
            self.waiting.push(Waiting { id, at, message });
        }
    }

    /// Whether it is time to tell of `day`, the last whole one.
    pub fn is_due(&self, day: Day, now: UtcMs) -> bool {
        self.last.is_none_or(|last| {
            // One from the future is of a clock that was wrong.
            let is_long_ago = !(last.at.0..last.at.0 + BETWEEN_MS).contains(&now.0);
            last.day != day && is_long_ago
        })
    }

    pub fn has_told(&self, day: Day) -> bool {
        self.last.is_some_and(|last| last.day == day)
    }

    pub fn tell(&mut self, day: Day, events: Vec<Event>, now: UtcMs, random: Random) {
        self.last = Some(Last { day, at: now });
        self.tally = Tally::default();
        let room = MOST_EVENTS.saturating_sub(self.today(now).events);
        let events = events.into_iter().take(room as usize);
        let events = events.filter_map(|event| {
            let id = id::new(random)?;
            Some(Told { id, event })
        });
        let events: Vec<_> = events.collect();
        self.today(now).events += u32::try_from(events.len()).unwrap_or(MOST_EVENTS);
        if !events.is_empty() {
            self.wait(now, Message::Usage(events), random);
        }
    }

    /// Whether there is something that could go now.
    pub fn has_next(&self, consent: Consent, now: UtcMs) -> bool {
        self.find(consent, now).is_some()
    }

    fn find(&self, consent: Consent, now: UtcMs) -> Option<usize> {
        let (sentry, posthog) = (self.sentry.is_over(now), self.posthog.is_over(now));
        self.waiting.iter().position(|waiting| {
            let is_over = match waiting.message.is_of_usage() {
                true => posthog,
                false => sentry,
            };
            is_over && waiting.message.may_be_sent(consent)
        })
    }

    /// The next message, and who it is from. Written down as tried before it is.
    pub fn next(
        &mut self,
        consent: Consent,
        now: UtcMs,
        random: Random,
    ) -> Option<(Waiting, String)> {
        let is_fresh = |it: &Waiting| (now.0 - it.at.0).abs() < TOO_OLD_MS;
        self.waiting.retain(is_fresh);
        let waiting = self.waiting.get(self.find(consent, now)?)?.clone();
        if self.id.is_none() {
            self.id = id::new(random);
        }
        let who = self.id.clone()?;
        self.pause_of(&waiting.message).begin(now);
        Some((waiting, who))
    }

    fn pause_of(&mut self, message: &Message) -> &mut Pause {
        match message.is_of_usage() {
            true => &mut self.posthog,
            false => &mut self.sentry,
        }
    }

    pub fn settle(&mut self, waiting: &Waiting, answer: Answer, now: UtcMs) {
        let pause = self.pause_of(&waiting.message);
        match answer {
            Answer::Settled => {
                *pause = Pause::default();
                self.waiting.retain(|it| it.id != waiting.id);
            }
            Answer::Later(time) => pause.at_least(now, time.unwrap_or_default()),
        }
    }
}

/// The folder it all lies in.
#[derive(Debug, Clone)]
pub struct Kept(PathBuf);

impl Kept {
    pub fn new(folder: PathBuf) -> Self {
        Self(folder)
    }

    pub fn folder(&self) -> &Path {
        &self.0
    }

    /// As it is now. One that cannot be read is one of another version, or damaged: then
    /// it begins anew, and at worst something is told twice.
    pub fn look(&self) -> State {
        let text = fs::read(self.0.join(FILE)).unwrap_or_default();
        serde_json::from_slice(&text).unwrap_or_default()
    }

    /// Nothing that `change` gives is to be acted on when this fails: it was not kept.
    pub fn change<T>(&self, change: impl FnOnce(&mut State) -> io::Result<T>) -> io::Result<T> {
        let _only = self.lock()?;
        let mut state = self.look();
        let before = state.clone();
        let given = change(&mut state)?;
        if state != before {
            write_whole(&self.0.join(FILE), &serde_json::to_vec(&state)?)?;
        }
        Ok(given)
    }

    /// Takes what was noted, and leaves nothing of what may not be sent.
    pub fn take(&self, consent: Consent, now: UtcMs, random: Random) -> io::Result<()> {
        self.change(|state| {
            let notes = notes::take(&self.0, state.taken)?;
            if !notes.is_empty() {
                state.taken += 1;
            }
            for note in notes {
                state.note(note, consent, now, random);
            }
            state.forget(consent);
            Ok(())
        })
    }

    /// Turns the switches. What waits under one that is off now is gone when this is done.
    pub fn turn(&self, consent: Consent, now: UtcMs, random: Random) -> io::Result<()> {
        // First, as a daemon may be sending.
        consent.write(&self.0)?;
        self.take(consent, now, random)
    }

    /// For the moment of a change. There must be such a folder, and a daemon makes it.
    fn lock(&self) -> io::Result<File> {
        let mut options = File::options();
        options.create(true).append(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let file = options.open(self.0.join(LOCK))?;
        file.lock()?;
        Ok(file)
    }
}
