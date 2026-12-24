//! Who sends: one daemon for each data folder, one message after the other, with nobody
//! waiting for it.

use std::fs::{File, TryLockError};
use std::io;
use std::path::Path;
use std::time::Duration;

use pacer_domain::{Day, UtcMs};
use pacer_ports::{Clock, Letter, Post, Reply};

use crate::consent::Consent;
use crate::crash::Crash;
use crate::daily::{self, Daily};
use crate::id::Random;
use crate::machine::Machine;
use crate::notes::{self, Note};
use crate::posthog::{self, PostHog};
use crate::sentry::{self, Sentry};
use crate::state::{Answer, Kept, Message, State, Waiting};
use crate::tally::Tally;
use crate::words::{Command, Version};

const LOCK: &str = "sender.lock";

/// For a message, which is a few kilobytes.
const PATIENCE: Duration = Duration::from_secs(30);

/// How long Pacer is on a machine before it first says how it is used: until then there is
/// little to say, and who tries it and takes it off again may want to turn this off first.
pub const SETTLING_MS: i64 = 10 * 60 * 1000;

/// What is counted is written down this often, so that little is lost when the daemon ends,
/// and `pacer telemetry show` is not far behind.
const WRITTEN_MS: i64 = 60 * 60 * 1000;

/// Where messages go. A build that was given no address has none.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Where {
    pub sentry: Option<Sentry>,
    pub posthog: Option<PostHog>,
}

impl Where {
    pub fn is_nowhere(&self) -> bool {
        self.sentry.is_none() && self.posthog.is_none()
    }

    /// What can be sent of what may be.
    pub fn of(&self, consent: Consent) -> Consent {
        Consent {
            crashes: consent.crashes && self.sentry.is_some(),
            usage: consent.usage && self.posthog.is_some(),
        }
    }
}

/// Who says it and how.
#[derive(Debug, Clone)]
pub struct Teller {
    pub to: Where,
    pub version: Version,
    pub machine: Machine,
    /// Whether this is the program in the Mac app, which sends nothing before the app has
    /// carried its own switches ([`Consent::holding`]).
    pub waits_for_app: bool,
    /// The folder of this person, for the scrubber.
    pub home: String,
}

/// What only a running daemon knows.
pub trait Knows {
    /// The calendar day here.
    fn today(&self, now: UtcMs) -> Day;
    /// What was counted since the last time this was asked.
    fn counted(&self) -> Tally;
    /// `None` while the store is not open, or not caught up yet.
    fn daily(&self, day: Day) -> Option<Daily>;
}

pub struct Reporter<'a> {
    pub teller: Teller,
    pub kept: Kept,
    pub clock: &'a dyn Clock,
    pub post: &'a dyn Post,
    pub random: Random,
    pub knows: &'a dyn Knows,
    /// [`SETTLING_MS`], but for tests.
    pub settling_ms: i64,
    /// When what was counted was last written down. `None` at first.
    pub written: Option<UtcMs>,
}

/// Only one daemon sends from a folder. `None` when another does.
pub fn only_one(folder: &Path) -> io::Result<Option<File>> {
    let mut options = File::options();
    options.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(folder.join(LOCK))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

impl Reporter<'_> {
    /// Takes what was noted, says how Pacer is used if it is time to, and sends what waits.
    /// Costs next to nothing when there is nothing to do, as nearly always.
    pub fn look(&mut self) -> io::Result<()> {
        let now = self.clock.now();
        let consent = self.consent();
        let state = self.kept.look();
        let has_notes = notes::any(self.kept.folder(), state.taken);
        if has_notes || state.has_more_than(consent) {
            self.kept.take(consent, now, self.random)?;
        }
        if consent.is_none() {
            return Ok(());
        }
        let is_late = self
            .written
            .is_none_or(|at| !(at.0..at.0 + WRITTEN_MS).contains(&now.0));
        if state.since.is_none() || is_late {
            self.write_down(consent, now)?;
        }
        if consent.usage {
            self.tell_the_day(now)?;
        }
        self.send()
    }

    fn consent(&self) -> Consent {
        let consent = Consent::holding(self.kept.folder(), self.teller.waits_for_app);
        self.teller.to.of(consent)
    }

    /// What was counted since the last time.
    fn write_down(&mut self, consent: Consent, now: UtcMs) -> io::Result<()> {
        let counted = self.knows.counted();
        self.kept.change(|state| {
            state.since.get_or_insert(now);
            if consent.usage {
                state.tally.add(counted);
            }
            Ok(())
        })?;
        self.written = Some(now);
        Ok(())
    }

    fn tell_the_day(&mut self, now: UtcMs) -> io::Result<()> {
        let day = Day(self.knows.today(now).0 - 1);
        let state = self.kept.look();
        let is_settled = state.since.is_some_and(|since| {
            let settling = since.0..since.0 + self.settling_ms;
            !settling.contains(&now.0)
        });
        if !(is_settled && state.is_due(day, now)) {
            return Ok(());
        }
        let Some(daily) = self.knows.daily(day) else {
            return Ok(());
        };
        self.write_down(self.consent(), now)?;
        let Teller {
            version, machine, ..
        } = &self.teller;
        self.kept.change(|state| {
            let events = daily::events(&daily, &state.tally, machine, version);
            state.tell(day, events, now, self.random);
            Ok(())
        })
    }

    fn send(&self) -> io::Result<()> {
        loop {
            // Each time anew: somebody may have turned it off meanwhile.
            let (consent, now) = (self.consent(), self.clock.now());
            if !self.kept.look().has_next(consent, now) {
                return Ok(());
            }
            let next = |state: &mut State| Ok(state.next(consent, now, self.random));
            let Some((waiting, who)) = self.kept.change(next)? else {
                return Ok(());
            };
            let answer = match self.teller.letter(&waiting, &who) {
                Some(letter) => self.bring(&letter),
                None => return Ok(()),
            };
            let now = self.clock.now();
            self.kept.change(|state| {
                state.settle(&waiting, answer, now);
                Ok(())
            })?;
        }
    }

    fn bring(&self, letter: &Written) -> Answer {
        let headers = [
            ("content-type", letter.form),
            ("x-sentry-auth", letter.auth.as_deref().unwrap_or_default()),
        ];
        let headers = match letter.auth {
            Some(_) => &headers[..],
            None => &headers[..1],
        };
        let reply = self.post.post(&Letter {
            url: &letter.url,
            headers,
            body: &letter.body,
            patience: PATIENCE,
        });
        reply.map_or(Answer::Later(None), |reply| read(&reply))
    }
}

/// A server that has no time, or a hotel's login page in its place, is asked again. One
/// that does not want the message would not want it later either.
fn read(reply: &Reply) -> Answer {
    match reply.status {
        200..=299 => Answer::Settled,
        408 | 425 | 429 | 300..=399 | 500..=599 => {
            let time = reply.header("retry-after");
            let seconds = time.and_then(|time| time.trim().parse().ok());
            Answer::Later(seconds.map(Duration::from_secs))
        }
        _ => Answer::Settled,
    }
}

/// A message as it goes over the network, but for what the connection adds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    pub url: String,
    pub form: &'static str,
    /// Sentry's key, which is in no body.
    pub auth: Option<String>,
    pub body: Vec<u8>,
}

impl Teller {
    /// `None` when there is nowhere to send such a message.
    pub fn letter(&self, waiting: &Waiting, who: &str) -> Option<Written> {
        let (id, home) = (&waiting.id, &self.home);
        let envelope = |event| sentry::envelope(id, who, event, home);
        let body = match &waiting.message {
            Message::Crash(crash) => envelope(sentry::crash(crash, &self.machine)),
            Message::Problem(noticed) => envelope(sentry::problem(noticed, &self.machine)),
            Message::Feedback(said) => sentry::said(id, who, said, &self.machine, home),
            Message::Usage(events) => {
                let to = self.to.posthog.as_ref()?;
                return Some(Written {
                    url: to.url.clone(),
                    form: "application/json",
                    auth: None,
                    body: posthog::batch(to, who, waiting.at, events, &self.home),
                });
            }
        };
        let to = self.to.sentry.as_ref()?;
        Some(Written {
            url: to.url.clone(),
            form: "application/x-sentry-envelope",
            auth: Some(to.auth()),
            body,
        })
    }
}

/// How many daemons were started, for [`Knows::counted`].
pub fn started() -> Tally {
    Tally {
        starts: 1,
        ..Tally::default()
    }
}

/// Whether the last daemon ended by itself soon after it began. Then the next one may too,
/// and what waits is to be sent before that can happen.
pub fn is_falling_over(folder: &Path) -> bool {
    const SOON_S: u64 = 60;
    let is_early = |crash: &Crash| crash.command == Command::of("daemon") && crash.after < SOON_S;
    let state = Kept::new(folder.to_owned()).look();
    let mut noted = notes::look(folder, state.taken).into_iter();
    let mut waiting = state.waiting.iter();
    noted.any(|note| matches!(note, Note::Crash(crash) if is_early(&crash)))
        || waiting.any(|it| matches!(&it.message, Message::Crash(crash) if is_early(crash)))
}

#[cfg(test)]
mod tests;
