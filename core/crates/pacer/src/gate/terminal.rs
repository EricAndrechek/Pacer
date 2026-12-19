//! The commands as people and scripts start them: the screen, the clock, and what the
//! store knows.

use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use pacer_domain::gate::Unread;
use pacer_domain::{ProviderId, UtcMs, WriterId};
use pacer_engine::limits::{Asked, DefaultLogin, Limits, Session};
use pacer_engine::{State, Work};
use pacer_platform_native::local_zone;
use pacer_ports::{Clock, Revision, SourceError, Store, StoreResult, Views};

use super::known::{Io, Known, Trouble};
use super::{Env, Task, answer, rotation};
use crate::clock::clock;
use crate::open::Pacer;

/// How long to wait for another command that is taking in the same readings.
const PATIENCE: Duration = Duration::from_secs(2);
/// How often a wait looks whether there is anything new. Looking costs two small reads.
const GLANCE: i64 = 2_000;
const DAY: i64 = 24 * 60 * 60 * 1000;

pub fn run(task: Task, words: Vec<std::ffi::OsString>) -> u8 {
    let all = std::env::vars_os();
    let texts =
        all.filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)));
    let env: Env = texts.collect();
    let clock = clock();
    let UtcMs(now) = clock.now();
    // No window that can be slept to resets later.
    let zone = local_zone(UtcMs(now - DAY), UtcMs(now + 60 * DAY));
    let mut words = lexopt::Parser::from_args(words);
    let mut known = FromStore {
        clock: clock.clone(),
        env: env.clone(),
        pacer: None,
        looked: None,
        seen: None,
        complaint: None,
    };
    let mut io = Screen { clock };
    answer(task, &mut words, &env, &mut io, &mut known, &zone).0
}

struct Screen {
    clock: Arc<dyn Clock>,
}

impl Io for Screen {
    // Who reads may have gone away, and the verdict counts without them.
    fn out(&mut self, text: &str) {
        let mut out = io::stdout().lock();
        let _ = out.write_all(text.as_bytes()).and_then(|()| out.flush());
    }

    fn err(&mut self, text: &str) {
        let _ = io::stderr().write_all(text.as_bytes());
    }

    fn now(&self) -> UtcMs {
        self.clock.now()
    }

    fn sleep(&mut self, seconds: f64) {
        self.clock.sleep(Duration::from_secs_f64(seconds.max(0.0)));
    }

    /// In short sleeps, each measured by the clock on the wall: a computer that was
    /// suspended sleeps on for what was left, and what it waited for can be long past.
    fn rest(&mut self, seconds: i64, or_at: Option<UtcMs>, news: &mut dyn FnMut() -> bool) {
        let UtcMs(began) = self.now();
        let mut until = began + seconds * 1000;
        if let Some(UtcMs(at)) = or_at.filter(|at| at.0 > began) {
            until = until.min(at);
        }
        loop {
            let UtcMs(now) = self.now();
            // A clock set back must not make it longer.
            if now >= until || now < began {
                return;
            }
            let left = (until - now).min(GLANCE);
            self.clock.sleep(Duration::from_millis(left.unsigned_abs()));
            if news() {
                return;
            }
        }
    }
}

/// What tells that there may be more to know than at the last look.
type Marks = (Option<SystemTime>, Option<Revision>);

struct FromStore {
    clock: Arc<dyn Clock>,
    env: Env,
    /// Opened when it is first needed: a verdict on file needs none of it.
    pacer: Option<Pacer>,
    /// When what is new was last taken in.
    looked: Option<UtcMs>,
    seen: Option<Marks>,
    /// Something that the person at the terminal has to know, once.
    complaint: Option<String>,
}

impl FromStore {
    fn open(&mut self) -> Result<&Pacer, Trouble> {
        if self.pacer.is_none() {
            let opened = Pacer::for_limits(self.clock.clone());
            self.pacer = Some(opened.map_err(|failure| silent(failure.message()))?);
        }
        self.pacer.as_ref().ok_or_else(|| silent("It is not open."))
    }

    /// Takes in what is new, once for each moment somebody asks about.
    fn catch_up(&mut self, now: UtcMs) -> Result<(), Trouble> {
        if self.looked == Some(now) {
            return Ok(());
        }
        let pacer = self.open()?;
        // Before reading, so that what comes meanwhile is news.
        let seen = marks(pacer);
        let fresh = pacer.catch_up(&Work {
            agents: &pacer.agents,
            patience: PATIENCE,
            looking: Duration::ZERO,
        });
        let mut complaint = match fresh.state {
            State::CaughtUp | State::Daemon | State::OtherCommand => None,
            State::NotStored(error) => Some(format!("could not be stored: {error}")),
        };
        for source in fresh.sources {
            match source.outcome {
                Ok(_) | Err(SourceError::Unavailable(_) | SourceError::Stopped) => {}
                Err(error) => complaint = Some(format!("could not be read: {error}")),
            }
        }
        if self.complaint.is_none() {
            self.complaint = complaint
                .map(|what| format!("the latest limits {what}. Judged by what was read before."));
        }
        self.seen = Some(seen);
        self.looked = Some(now);
        Ok(())
    }

    fn ask<T>(
        &mut self,
        now: UtcMs,
        question: impl Fn(&Asked<'_>) -> StoreResult<T>,
    ) -> Result<T, Trouble> {
        let heartbeat = rotation::read(&self.env, now);
        let pacer = self.open()?;
        let agent: &ProviderId = &pacer.agents[0].id;
        let here: &WriterId = pacer.store.id();
        let asked = Asked {
            views: &pacer.store,
            agent,
            here,
            now,
            switched_to: heartbeat.as_ref().map(|beat| beat.active.as_str()),
        };
        question(&asked).map_err(|error| silent(&format!("The store cannot be read: {error}.")))
    }
}

fn marks(pacer: &Pacer) -> Marks {
    let inbox = fs::metadata(&pacer.inbox).and_then(|about| about.modified());
    (inbox.ok(), pacer.store.revision().ok())
}

fn silent(why: &str) -> Trouble {
    Trouble {
        kind: Unread::Silent,
        words: format!("pace: no Pacer to read — {why} Proceeding ungated."),
        passes: false,
    }
}

impl Known for FromStore {
    fn limits(&mut self, now: UtcMs) -> Result<Limits, Trouble> {
        self.catch_up(now)?;
        self.ask(now, |asked| asked.limits())
    }

    fn session(&mut self, id: &str, now: UtcMs) -> Option<Session> {
        self.catch_up(now).ok()?;
        self.ask(now, |asked| asked.session(id)).ok()?
    }

    fn default_login(&mut self, now: UtcMs) -> Option<DefaultLogin> {
        self.ask(now, |asked| asked.default_login()).ok()?
    }

    /// No source tells yet which login a configuration folder has.
    fn profile(&mut self, _folder: &str) -> Option<String> {
        None
    }

    fn has_news(&mut self) -> bool {
        let now = self.pacer.as_ref().map(marks);
        now.is_some() && now != self.seen
    }

    fn complaint(&mut self) -> Option<String> {
        self.complaint.take()
    }

    fn nothing_read(&self) -> String {
        let inbox: Option<PathBuf> = self.pacer.as_ref().map(|pacer| pacer.inbox.clone());
        let missing = inbox.filter(|inbox| !inbox.is_dir());
        match missing {
            Some(inbox) => format!(
                "pace: Pacer is not set up to hear of limits: there is no {}. Proceeding ungated.",
                inbox.display()
            ),
            None => "pace: Pacer knows no limits that stand now. Claude Code tells them with each \
                     answer, when Pacer's plugin or statusline step is on. Proceeding ungated."
                .to_owned(),
        }
    }
}
