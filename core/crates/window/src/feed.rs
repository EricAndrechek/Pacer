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
    /// `/v1/accounts` as last heard: the names and who is signed in.
    names: Option<Accounts>,
}

impl<F: FnMut(Told)> Feed<F> {
    fn new(engine: Engine, tell: F) -> Self {
        Self {
            engine,
            tell,
            known: Known::default(),
            state: State::Looking,
            revision: None,
            names: None,
        }
    }

    fn run(mut self) {
        let mut wait = Duration::from_secs(1);
        loop {
            match self.load() {
                Ok(()) => {
                    self.state = State::Answering;
                    self.say();
                    let began = clock::instant();
                    self.listen();
                    // A stream that held is a daemon that was there: ask again at once. One that
                    // ended within a second (a daemon that answers the questions and not
                    // `/v1/changes`, or that closes it at once) is waited for, or this would
                    // ask without end.
                    if began.elapsed() < Duration::from_secs(1) {
                        clock::sleep(wait);
                        wait = (wait * 2).min(Duration::from_secs(5));
                    } else {
                        wait = Duration::from_secs(1);
                    }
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
        let sessions = has(Changed::Sessions);
        if accounts || limits {
            self.limits(accounts)?;
        }
        if usage {
            self.today()?;
        }
        if usage || sessions {
            self.happening()?;
        }
        if settings {
            self.settings()?;
        }
        Ok(accounts || limits || usage || sessions || settings)
    }

    /// A reset, the end of the day or of the minute between `from` (not included) and `to`:
    /// what each changes is asked again. After a suspend more than one has passed, and at
    /// midnight two fall on the same instant, so each is looked at.
    fn clock_moved(&mut self, from: UtcMs, to: UtcMs) -> Result<bool, Trouble> {
        let passed = |at: Option<UtcMs>| at.is_some_and(|at| at.0 > from.0 && at.0 <= to.0);
        let minute = passed(self.known.now.as_ref().and_then(|now| now.ends_at));
        let day = passed(self.known.today.as_ref().and_then(|today| today.ends_at));
        let reset = self
            .known
            .accounts
            .iter()
            .flat_map(|account| &account.limits)
            .any(|limit| passed(limit.resets_at));
        if minute {
            self.happening()?;
        }
        if day {
            self.today()?;
        }
        if reset {
            self.limits(false)?;
        }
        Ok(minute || day || reset)
    }

    fn get<T: for<'a> serde::Deserialize<'a>>(&self, path: &str) -> Result<T, Trouble> {
        let text = self.engine.get(path)?;
        answers::read(&text).ok_or(Trouble::NotAnswering)
    }

    fn limits(&mut self, with_accounts: bool) -> Result<(), Trouble> {
        let limits: AllLimits = self.get("/v1/limits")?;
        // The names are those last heard, kept even for an account that had no limits then and
        // has its first now; one that is not among them is asked for.
        let unknown = |names: &Accounts| {
            limits.accounts.iter().any(|of| {
                of.account
                    .as_deref()
                    .is_some_and(|id| !names.accounts.iter().any(|one| one.id == id))
            })
        };
        let heard = match self.names.take() {
            Some(names) if !with_accounts && !unknown(&names) => names,
            _ => self.get("/v1/accounts")?,
        };
        let mut found = screen::accounts(&heard, &limits);
        self.names = Some(heard);
        for account in &mut found {
            let Some(id) = account.id.clone() else {
                continue;
            };
            // One question for all of an account's windows, as the Mac asks.
            if let Some(path) = screen::readings_path(&id, &account.limits) {
                let readings: Readings = self.get(&path)?;
                for limit in &mut account.limits {
                    limit.line = screen::line(&readings, limit);
                }
            }
        }
        self.known.accounts = found;
        self.seen(limits.revision);
        Ok(())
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
            // The smallest of a load's answers: a change between two of them is then asked
            // again by `/v1/changes?since=`, not skipped.
            self.revision = Some(self.revision.map_or(revision, |known| known.min(revision)));
        }
    }
}

#[cfg(all(test, unix))]
#[allow(clippy::disallowed_methods, clippy::expect_used)] // tests wait and may panic
mod tests {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::engine::Door;
    use crate::screen::{NowKnown, TodayKnown};

    /// A daemon that answers every question with `{}` and has no `/v1/changes`; it keeps the
    /// paths it was asked.
    fn stub(name: &str) -> (Engine, Arc<Mutex<Vec<String>>>, PathBuf) {
        let folder =
            std::env::temp_dir().join(format!("pacer-window-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("folder");
        let socket = folder.join("pacer.sock");
        let listener = UnixListener::bind(&socket).expect("bind");
        let asked = Arc::new(Mutex::new(Vec::new()));
        let kept = asked.clone();
        std::thread::spawn(move || {
            for mut line in listener.incoming().flatten() {
                let mut buffer = [0u8; 4096];
                let Ok(length) = line.read(&mut buffer) else {
                    continue;
                };
                let text = String::from_utf8_lossy(&buffer[..length]).into_owned();
                let path = text.split(' ').nth(1).unwrap_or_default().to_owned();
                let answer = if path.starts_with("/v1/changes") {
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                } else {
                    "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}"
                };
                if let Ok(mut kept) = kept.lock() {
                    kept.push(path);
                }
                let _ = line.write_all(answer.as_bytes());
            }
        });
        let engine = Engine {
            door: Door::Socket(socket),
            data: folder.clone(),
        };
        (engine, asked, folder)
    }

    #[test]
    fn a_daemon_without_changes_is_not_asked_without_end() {
        let (engine, asked, folder) = stub("nochanges");
        follow(engine, |_| {});
        std::thread::sleep(Duration::from_millis(2500));
        let count = asked.lock().map(|asked| asked.len()).unwrap_or(0);
        // A load is about ten questions, and one more for `/v1/changes`; with the waits of 1 and
        // 2 seconds that is two loads at most in this time.
        assert!(count > 0 && count < 100, "{count} requests");
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn at_midnight_both_the_hour_and_the_day_are_asked_again() {
        let (engine, asked, folder) = stub("midnight");
        let mut feed = Feed::new(engine, |_| {});
        let at = UtcMs(1_000_000);
        feed.known.now = Some(NowKnown {
            ends_at: Some(at),
            ..NowKnown::default()
        });
        feed.known.today = Some(TodayKnown {
            date: pacer_domain::Day(1),
            cost: None,
            requests: 0,
            unpriced: 0,
            tokens: 0,
            ends_at: Some(at),
            ratio: None,
        });
        assert_eq!(
            feed.clock_moved(UtcMs(0), UtcMs(2_000_000)).ok(),
            Some(true)
        );
        let asked = asked.lock().map(|asked| asked.clone()).unwrap_or_default();
        assert!(
            asked.iter().any(|path| path.starts_with("/v1/sessions")),
            "{asked:?}"
        );
        assert!(
            asked.iter().any(|path| path.starts_with("/v1/usage/daily")),
            "{asked:?}"
        );
        // Nothing has passed after it.
        assert_eq!(
            feed.clock_moved(UtcMs(2_000_000), UtcMs(3_000_000)).ok(),
            Some(false)
        );
        let _ = std::fs::remove_dir_all(&folder);
    }
}
