// SPDX-License-Identifier: MIT
//! Following the daemon on a thread of its own: everything once, then only what each event of
//! `/v1/changes` names, and again at the two moments that no event tells of (a reset, the end of
//! the day). The window is handed what to draw; it never waits for an answer.

use std::time::Duration;

use pacer_api::Changed;
use pacer_domain::UtcMs;

use crate::answers::{
    self, Accounts, AllLimits, Compared, Daily, Readings, Sessions, Settings, Usage,
};
use crate::clock;
use crate::engine::{Engine, Next, Trouble};
use crate::screen::{self, Engine as State, Known};
use crate::words::Time;

/// What the window is handed.
#[derive(Debug, Clone, PartialEq)]
pub struct Told {
    pub known: Known,
    pub engine: State,
}

/// Longer than the daemon's keepalive (20 s), so a quiet stream is not taken for a gone one.
const QUIET: Duration = Duration::from_secs(45);

/// Starts following. `tell` is called on the feed's thread.
pub fn follow(engine: Engine, tell: impl FnMut(Told) + Send + 'static) {
    let spawned = std::thread::Builder::new()
        .name("pacer-feed".to_owned())
        .spawn(move || Feed::new(engine, tell).run());
    if spawned.is_err() {
        eprintln!("pacer-window: cannot start the thread that reads the engine");
    }
}

struct Feed<F> {
    engine: Engine,
    tell: F,
    known: Known,
    state: State,
    /// The daemon's revision that everything known is as of.
    revision: Option<u64>,
}

impl<F: FnMut(Told)> Feed<F> {
    fn new(engine: Engine, tell: F) -> Self {
        Self {
            engine,
            tell,
            known: Known::default(),
            state: State::Looking,
            revision: None,
        }
    }

    fn run(mut self) {
        let mut wait = Duration::from_secs(1);
        loop {
            match self.load() {
                Ok(()) => {
                    self.state = State::Answering;
                    self.say();
                    wait = Duration::from_secs(1);
                    self.listen();
                }
                Err(trouble) => {
                    self.lost(&trouble);
                    // A socket that is not there is found out at once, so trying is cheap; a
                    // daemon that hangs is given longer.
                    clock::sleep(wait);
                    wait = (wait * 2).min(Duration::from_secs(5));
                }
            }
            // Whoever answers next may be another daemon, with revisions of its own.
            self.revision = None;
        }
    }

    fn lost(&mut self, trouble: &Trouble) {
        let state = match (trouble, self.state) {
            // Numbers were there: they stay, with their ages, under the line that says so.
            (_, State::Answering | State::NotAnswering) => State::NotAnswering,
            (Trouble::NotRunning, _) => State::NotRunning,
            _ => State::NotAnswering,
        };
        if state != self.state {
            self.state = state;
            self.say();
        }
    }

    fn say(&mut self) {
        (self.tell)(Told {
            known: self.known.clone(),
            engine: self.state,
        });
    }

    /// Everything, as after a start.
    fn load(&mut self) -> Result<(), Trouble> {
        self.limits(true)?;
        self.today()?;
        self.happening()?;
        self.settings()?;
        Ok(())
    }

    /// Follows `/v1/changes` until it ends.
    fn listen(&mut self) {
        let mut changing = match self.engine.changes(self.revision) {
            Ok(changing) => changing,
            Err(trouble) => return self.lost(&trouble),
        };
        let mut checked = clock::now();
        loop {
            let now = clock::now();
            let wait = match screen::next_moment(&self.known, checked) {
                Some(at) => Duration::from_millis((at.0 - now.0).max(0) as u64).min(QUIET),
                None => QUIET,
            };
            let next = changing.next(wait);
            let asked = match next {
                Next::Gone => return self.lost(&Trouble::NotAnswering),
                Next::Changed(changes) => self.changed(&changes),
                Next::Quiet => self.clock_moved(checked, clock::now()),
            };
            checked = clock::now();
            match asked {
                Ok(true) => self.say(),
                Ok(false) => {}
                Err(trouble) => return self.lost(&trouble),
            }
        }
    }

    /// Asks again what the event's topics name. Whether anything was asked.
    fn changed(&mut self, changes: &answers::Changes) -> Result<bool, Trouble> {
        let has = |topic: Changed| {
            let name = serde_json::to_value(topic).ok();
            let name = name.as_ref().and_then(|name| name.as_str());
            changes.topics.iter().any(|it| Some(it.as_str()) == name)
        };
        if let Some(revision) = changes.revision {
            self.revision = Some(revision);
        }
        let (accounts, limits) = (has(Changed::Accounts), has(Changed::Limits));
        let (usage, settings) = (has(Changed::Usage), has(Changed::Settings));
        if accounts || limits {
            self.limits(accounts)?;
        }
        if usage {
            self.today()?;
        }
        if usage || has(Changed::Sessions) {
            self.happening()?;
        }
        if settings {
            self.settings()?;
        }
        Ok(accounts || limits || usage || settings)
    }

    /// A reset or the end of the day between `from` and `to`: what it changes is asked again.
    fn clock_moved(&mut self, from: UtcMs, to: UtcMs) -> Result<bool, Trouble> {
        let Some(moment) = screen::next_moment(&self.known, from).filter(|at| at.0 <= to.0) else {
            return Ok(false);
        };
        let hour_ended = self
            .known
            .now
            .as_ref()
            .and_then(|now| now.ends_at)
            .is_some_and(|ends| ends.0 == moment.0);
        if hour_ended {
            self.happening()?;
            return Ok(true);
        }
        let day_ended = self
            .known
            .today
            .as_ref()
            .and_then(|today| today.ends_at)
            .is_some_and(|ends| ends.0 == moment.0);
        if day_ended {
            self.today()?;
        } else {
            self.limits(false)?;
        }
        Ok(true)
    }

    fn get<T: for<'a> serde::Deserialize<'a>>(&self, path: &str) -> Result<T, Trouble> {
        let text = self.engine.get(path)?;
        answers::read(&text).ok_or(Trouble::NotAnswering)
    }

    fn limits(&mut self, with_accounts: bool) -> Result<(), Trouble> {
        let accounts: Accounts = if with_accounts || self.known.accounts.is_empty() {
            self.get("/v1/accounts")?
        } else {
            self.accounts_as_known()
        };
        let limits: AllLimits = self.get("/v1/limits")?;
        let mut found = screen::accounts(&accounts, &limits);
        for account in &mut found {
            let Some(id) = account.id.clone() else {
                continue;
            };
            for limit in &mut account.limits {
                if let Some(path) = screen::readings_path(&id, limit) {
                    let readings: Readings = self.get(&path)?;
                    limit.line = screen::line(&readings, limit);
                }
            }
        }
        self.known.accounts = found;
        self.seen(limits.revision);
        Ok(())
    }

    /// The names and who is signed in, as last heard, for a change of limits alone.
    fn accounts_as_known(&self) -> Accounts {
        let accounts = self.known.accounts.iter().filter_map(|known| {
            Some(answers::Account {
                id: known.id.clone()?,
                label: Some(known.name.clone()),
                display_name: None,
                is_active: known.signed_in,
                unattributed: false,
            })
        });
        Accounts {
            active_account_id: None,
            accounts: accounts.collect(),
        }
    }

    fn today(&mut self) -> Result<(), Trouble> {
        let daily: Daily = self.get("/v1/usage/daily?days=1")?;
        let Some(date) = daily.today.clone() else {
            self.known.today = None;
            return Ok(());
        };
        let usage: Usage = self.get(&format!("/v1/usage?from={date}&to={date}"))?;
        // Older daemons have no comparison: the card goes without it.
        let compared: Option<Compared> = self.get("/v1/usage/compared").ok();
        self.known.today = screen::today(&daily, &usage, compared.as_ref());
        self.seen(usage.revision);
        Ok(())
    }

    /// What each account has used all told, and the Now card: the last two hours, the session
    /// used last and what it cost.
    fn happening(&mut self) -> Result<(), Trouble> {
        let totals: Usage = self.get("/v1/usage?by=account")?;
        self.known.totals = screen::totals(&totals);
        let zone = clock::System;
        let time = Time {
            now: clock::now(),
            zone: &zone,
            hour12: false,
        };
        let hours: Usage = self.get(&screen::hours_path(&time))?;
        let sessions: Sessions = self.get("/v1/sessions?within=604800")?;
        let session_use: Option<Usage> = match sessions.sessions.first() {
            Some(session) => Some(self.get(&format!(
                "/v1/usage?session={}",
                screen::escape(&session.session_id)
            ))?),
            None => None,
        };
        self.known.now = Some(screen::now(&hours, &sessions, session_use.as_ref(), &time));
        self.seen(totals.revision);
        Ok(())
    }

    fn settings(&mut self) -> Result<(), Trouble> {
        // At a port without a token the daemon does not tell them (403): Settings says so, and
        // the rest is drawn.
        match self.get::<Settings>("/v1/settings") {
            Ok(settings) => {
                self.known.settings = screen::settings(&settings);
                self.seen(settings.revision);
                Ok(())
            }
            Err(Trouble::Said(..)) => Ok(()),
            Err(trouble) => Err(trouble),
        }
    }

    fn seen(&mut self, revision: Option<u64>) {
        if let Some(revision) = revision {
            self.revision = Some(self.revision.map_or(revision, |known| known.max(revision)));
        }
    }
}
