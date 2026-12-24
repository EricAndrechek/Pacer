// SPDX-License-Identifier: MIT
//! Following the daemon on a thread of its own: everything once, then only what each event of
//! `/v1/changes` names, and again at the two moments that no event tells of (a reset, the end of
//! the day). The window is handed what to draw; it never waits for an answer.
//!
//! While no window is open only the tray shows anything, and it has the limits and today's
//! cost: the charts' readings, the Now card, each account's totals and Settings are then not
//! asked for ([`Watched`]). They are the long answers, and the daemon has changes to tell of
//! every few seconds while agents work.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pacer_api::Changed;
use pacer_domain::UtcMs;

use crate::answers::{
    self, Accounts, AllLimits, Compared, Daily, Readings, Sessions, Settings, Usage,
};
use crate::clock;
use crate::engine::{Changing, Engine, Hangup, Next, Trouble};
use crate::screen::{self, Engine as State, Known, Since};
use crate::words::Time;

/// What the window is handed.
#[derive(Debug, Clone, PartialEq)]
pub struct Told {
    pub known: Known,
    pub engine: State,
}

/// Longer than the daemon's keepalive (20 s), so a quiet stream is not taken for a gone one.
const QUIET: Duration = Duration::from_secs(45);

/// The charts' readings are asked whole again after this long, for what the questions in
/// between cannot have: a reading told later than they look back.
const WHOLE_AGAIN: Duration = Duration::from_secs(30 * 60);

/// Whether a window is open, as its thread says it and the feed's reads it.
#[derive(Clone, Default)]
pub struct Watched {
    inner: Arc<Inner>,
}

#[derive(Default)]
struct Inner {
    open: AtomicBool,
    /// A window opened, and not everything it draws is known as of now.
    anew: AtomicBool,
    /// How to end the feed's wait on `/v1/changes`, while it waits.
    waiting: Mutex<Option<Hangup>>,
}

impl Watched {
    /// A window opened or the last one closed. One that opens gets everything asked again at
    /// once: the feed is woken from its wait, which may otherwise last until the next change.
    pub fn set(&self, open: bool) {
        let was = self.inner.open.swap(open, Ordering::SeqCst);
        if open && !was {
            self.inner.anew.store(true, Ordering::SeqCst);
            if let Ok(waiting) = self.inner.waiting.lock()
                && let Some(hangup) = waiting.as_ref()
            {
                hangup.now();
            }
        }
    }

    fn is_open(&self) -> bool {
        self.inner.open.load(Ordering::SeqCst)
    }

    /// Whether a window opened since this was last asked.
    fn opened(&self) -> bool {
        self.inner.anew.swap(false, Ordering::SeqCst)
    }

    fn waits(&self, hangup: Option<Hangup>) {
        if let Ok(mut waiting) = self.inner.waiting.lock() {
            *waiting = hangup;
        }
    }
}

/// Why following `/v1/changes` ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ended {
    /// The daemon closed it, went away, or did not answer a question.
    Lost,
    /// A window opened: everything is asked again, and nothing was lost.
    Opened,
}

/// Starts following. `tell` is called on the feed's thread.
pub fn follow(engine: Engine, watched: Watched, tell: impl FnMut(Told) + Send + 'static) {
    let spawned = std::thread::Builder::new()
        .name("pacer-feed".to_owned())
        .spawn(move || Feed::new(engine, watched, tell).run());
    if spawned.is_err() {
        eprintln!("pacer-window: cannot start the thread that reads the engine");
    }
}

struct Feed<F> {
    engine: Engine,
    watched: Watched,
    tell: F,
    known: Known,
    state: State,
    /// The daemon's revision that everything known is as of.
    revision: Option<u64>,
    /// `/v1/accounts` as last heard: the names and who is signed in.
    names: Option<Accounts>,
    /// When the charts' readings were last asked whole.
    whole_at: Option<Instant>,
}

impl<F: FnMut(Told)> Feed<F> {
    fn new(engine: Engine, watched: Watched, tell: F) -> Self {
        Self {
            engine,
            watched,
            tell,
            known: Known::default(),
            state: State::Looking,
            revision: None,
            names: None,
            whole_at: None,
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
                    let ended = self.listen();
                    // A stream that held is a daemon that was there: ask again at once. One that
                    // ended within a second (a daemon that answers the questions and not
                    // `/v1/changes`, or that closes it at once) is waited for, or this would
                    // ask without end. Not one that this program ended, for a window.
                    if ended == Ended::Opened {
                        wait = Duration::from_secs(1);
                    } else if began.elapsed() < Duration::from_secs(1) {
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

    fn lost(&mut self, trouble: &Trouble) -> Ended {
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
        Ended::Lost
    }

    fn say(&mut self) {
        (self.tell)(Told {
            known: self.known.clone(),
            engine: self.state,
        });
    }

    /// Everything that is shown, as after a start: with a window, all of it.
    fn load(&mut self) -> Result<(), Trouble> {
        // Before the questions: a window that opens during them has them asked once more.
        self.watched.opened();
        self.limits(true, true)?;
        self.today()?;
        if self.watched.is_open() {
            self.happening()?;
            self.settings()?;
        }
        Ok(())
    }

    /// Follows `/v1/changes` until it ends.
    fn listen(&mut self) -> Ended {
        let mut changing = match self.engine.changes(self.revision) {
            Ok(changing) => changing,
            Err(trouble) => return self.lost(&trouble),
        };
        self.watched.waits(changing.hangup());
        let ended = self.listen_to(&mut changing);
        self.watched.waits(None);
        ended
    }

    fn listen_to(&mut self, changing: &mut Changing) -> Ended {
        let mut checked = clock::now();
        loop {
            // Also one that opened before there was a wait to end.
            if self.watched.opened() {
                return Ended::Opened;
            }
            let now = clock::now();
            let wait = match screen::next_moment(&self.known, checked) {
                Some(at) => Duration::from_millis((at.0 - now.0).max(0) as u64).min(QUIET),
                None => QUIET,
            };
            let next = changing.next(wait);
            let asked = match next {
                Next::Gone if self.watched.opened() => return Ended::Opened,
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
            self.limits(accounts, false)?;
        }
        // The Now card, the totals and Settings are the window's alone.
        let open = self.watched.is_open();
        let (happening, settings) = (open && (usage || sessions), open && settings);
        if usage {
            self.today()?;
        }
        if happening {
            self.happening()?;
        }
        if settings {
            self.settings()?;
        }
        Ok(accounts || limits || usage || happening || settings)
    }

    /// A reset, the end of the day or of the minute between `from` (not included) and `to`:
    /// what each changes is asked again. After a suspend more than one has passed, and at
    /// midnight two fall on the same instant, so each is looked at.
    fn clock_moved(&mut self, from: UtcMs, to: UtcMs) -> Result<bool, Trouble> {
        let passed = |at: Option<UtcMs>| at.is_some_and(|at| at.0 > from.0 && at.0 <= to.0);
        // The Now card is the window's alone; one that opens asks for all of it.
        let minute =
            self.watched.is_open() && passed(self.known.now.as_ref().and_then(|now| now.ends_at));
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
            self.limits(false, false)?;
        }
        Ok(minute || day || reset)
    }

    fn get<T: for<'a> serde::Deserialize<'a>>(&self, path: &str) -> Result<T, Trouble> {
        let text = self.engine.get(path)?;
        answers::read(&text).ok_or(Trouble::NotAnswering)
    }

    /// `everything` when all is asked anew, as at a start and when a window opens: every chart
    /// whole then.
    fn limits(&mut self, with_accounts: bool, everything: bool) -> Result<(), Trouble> {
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
        // The charts are the window's alone, and their readings the longest answers there are:
        // whole when everything is asked, and now and then, for what was told later than
        // `TOLD_LATE` covers; else what came since.
        let open = self.watched.is_open();
        let whole = everything || self.whole_at.is_none_or(|at| at.elapsed() >= WHOLE_AGAIN);
        for account in &mut found {
            let Some(id) = account.id.clone() else {
                continue;
            };
            let before = self.known.accounts.iter().find(|it| it.id == account.id);
            let before = before.map_or(&[][..], |it| &it.limits);
            // Without a window what was drawn last stays until one opens and asks, as far as
            // it is of the window that the limit is in now.
            let since = match (open, whole) {
                (false, _) => Since::Nothing,
                (true, true) => Since::Whole,
                (true, false) => screen::readings_since(before, &account.limits),
            };
            // One question for all of an account's windows, as the Mac asks.
            let path = match since {
                Since::Nothing => None,
                Since::From(from) => screen::readings_from(&id, &account.limits, from),
                Since::Whole => screen::readings_path(&id, &account.limits),
            };
            let readings: Option<Readings> = path.map(|path| self.get(&path)).transpose()?;
            for limit in &mut account.limits {
                limit.line = match (since, &readings) {
                    (Since::Nothing, _) => screen::line_kept(before, limit),
                    (Since::From(from), Some(readings)) => {
                        screen::line_grown(before, limit, from, readings)
                    }
                    (Since::Whole, Some(readings)) => screen::line(readings, limit),
                    // A limit without a reset has no chart.
                    (_, None) => Vec::new(),
                };
            }
            screen::thin(&mut account.limits);
        }
        if open && whole {
            self.whole_at = Some(clock::instant());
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
        // The comparison is the window's alone: the tray has the cost. Older daemons have none,
        // and the card goes without it.
        let compared: Option<Compared> = match self.watched.is_open() {
            true => self.get("/v1/usage/compared").ok(),
            false => None,
        };
        let before = self.known.today.take();
        self.known.today = screen::today(&daily, &usage, compared.as_ref());
        if compared.is_none()
            && let (Some(today), Some(before)) = (&mut self.known.today, before)
            && today.date == before.date
        {
            // As last heard, until a window opens and asks.
            today.ratio = before.ratio;
        }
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

    fn recorded(path: &str) -> String {
        let path = format!("{}/../../{path}", env!("CARGO_MANIFEST_DIR"));
        std::fs::read_to_string(&path).expect("a recorded answer")
    }

    /// A daemon with two accounts and their limits, as recorded for the engine's own tests,
    /// and a `/v1/changes` that stays open and says nothing. It keeps the paths it was asked.
    fn daemon(name: &str) -> (Engine, Arc<Mutex<Vec<String>>>, PathBuf) {
        let folder =
            std::env::temp_dir().join(format!("pacer-window-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("folder");
        let socket = folder.join("pacer.sock");
        let listener = UnixListener::bind(&socket).expect("bind");
        let asked = Arc::new(Mutex::new(Vec::new()));
        let kept = asked.clone();
        let screens = "crates/pacer/tests/screens";
        let limits = recorded(&format!("{screens}/limits.json"));
        let accounts = recorded(&format!("{screens}/accounts.json"));
        let daily = recorded("testdata/api/usage-daily.json");
        std::thread::spawn(move || {
            for mut line in listener.incoming().flatten() {
                let mut buffer = [0u8; 4096];
                let Ok(length) = line.read(&mut buffer) else {
                    continue;
                };
                let text = String::from_utf8_lossy(&buffer[..length]).into_owned();
                let path = text.split(' ').nth(1).unwrap_or_default().to_owned();
                if let Ok(mut kept) = kept.lock() {
                    kept.push(path.clone());
                }
                if path.starts_with("/v1/changes") {
                    let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n";
                    let _ = line.write_all(head.as_bytes());
                    // Open until the other end goes.
                    std::thread::spawn(
                        move || while line.read(&mut buffer).is_ok_and(|n| n > 0) {},
                    );
                    continue;
                }
                let body = match path.split('?').next().unwrap_or_default() {
                    "/v1/limits" => limits.as_str(),
                    "/v1/accounts" => accounts.as_str(),
                    "/v1/usage/daily" => daily.as_str(),
                    _ => "{}",
                };
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = line.write_all(head.as_bytes());
                let _ = line.write_all(body.as_bytes());
            }
        });
        let engine = Engine {
            door: Door::Socket(socket),
            data: folder.clone(),
        };
        (engine, asked, folder)
    }

    /// What was asked since the last time, without what comes after a `?`.
    fn taken(asked: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
        let asked = asked.lock().map(|mut asked| std::mem::take(&mut *asked));
        let plain = |path: String| path.split('?').next().unwrap_or_default().to_owned();
        let mut asked: Vec<String> = asked.unwrap_or_default().into_iter().map(plain).collect();
        asked.sort();
        asked.dedup();
        asked
    }

    fn every_topic() -> answers::Changes {
        answers::read(
            r#"{"revision":7,"topics":["accounts","limits","usage","sessions","settings"]}"#,
        )
        .expect("changes")
    }

    #[test]
    fn without_a_window_only_what_the_tray_shows_is_asked() {
        let (engine, asked, folder) = daemon("tray");
        let watched = Watched::default();
        let mut feed = Feed::new(engine, watched.clone(), |_| {});
        let tray = ["/v1/accounts", "/v1/limits", "/v1/usage", "/v1/usage/daily"];
        feed.load().expect("a load");
        assert_eq!(taken(&asked), tray);
        assert_eq!(feed.changed(&every_topic()).ok(), Some(true));
        assert_eq!(taken(&asked), tray);
        // Sessions and settings change nothing that the tray shows.
        let window_s: answers::Changes =
            answers::read(r#"{"revision":8,"topics":["sessions","settings"]}"#).expect("changes");
        assert_eq!(feed.changed(&window_s).ok(), Some(false));
        assert_eq!(taken(&asked), [""; 0]);
        // The tray's rows are there all the same.
        let limits: usize = feed.known.accounts.iter().map(|it| it.limits.len()).sum();
        assert!(limits > 1, "{:?}", feed.known.accounts);

        watched.set(true);
        feed.load().expect("a load");
        let all = [
            "/v1/accounts",
            "/v1/limits",
            "/v1/limits/readings",
            "/v1/sessions",
            "/v1/settings",
            "/v1/usage",
            "/v1/usage/compared",
            "/v1/usage/daily",
        ];
        assert_eq!(taken(&asked), all);
        assert_eq!(feed.changed(&every_topic()).ok(), Some(true));
        // All but the charts' readings: no limit was read again.
        let again: Vec<&str> = all
            .into_iter()
            .filter(|it| !it.ends_with("/readings"))
            .collect();
        assert_eq!(taken(&asked), again);
        assert_eq!(feed.changed(&window_s).ok(), Some(true));
        assert_eq!(taken(&asked), ["/v1/sessions", "/v1/settings", "/v1/usage"]);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_chart_s_line_stays_as_it_was_while_no_window_asks_for_it() {
        let (engine, _, folder) = daemon("line");
        let watched = Watched::default();
        let mut feed = Feed::new(engine, watched, |_| {});
        feed.load().expect("a load");
        let limit = feed.known.accounts[0].limits[0].clone();
        let starts = limit.starts_at().expect("a window");
        // One reading of the window before, and two of this one.
        let line = vec![
            (UtcMs(starts.0 - 1), 80.0),
            (starts, 1.0),
            (UtcMs(starts.0 + 60_000), 2.0),
        ];
        feed.known.accounts[0].limits[0].line = line.clone();
        feed.limits(false, false).expect("the limits");
        assert_eq!(feed.known.accounts[0].limits[0].line, line[1..]);
        assert!(feed.known.accounts[0].limits[1].line.is_empty());
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_limit_read_again_asks_what_came_since_and_a_change_of_another_asks_nothing() {
        let (engine, asked, folder) = daemon("since");
        let watched = Watched::default();
        watched.set(true);
        let mut feed = Feed::new(engine, watched, |_| {});
        let charts = |asked: &Arc<Mutex<Vec<String>>>| {
            let asked = asked.lock().map(|mut asked| std::mem::take(&mut *asked));
            let mut asked = asked.unwrap_or_default();
            asked.retain(|path| path.starts_with("/v1/limits/readings"));
            asked
        };
        // With a window, a load asks the chart of every account from where its windows began.
        feed.load().expect("a load");
        assert_eq!(charts(&asked).len(), feed.known.accounts.len());
        let starts = feed.known.accounts[0].limits[0]
            .starts_at()
            .expect("a window");
        let minutes = |minutes: i64| UtcMs(starts.0 + minutes * 60_000);
        let line = vec![(starts, 1.0), (minutes(10), 2.0), (minutes(20), 3.0)];
        feed.known.accounts[0].limits[0].line = line.clone();

        // A change that read no limit again, as when another program asks about a login.
        feed.limits(false, false).expect("the limits");
        assert_eq!(charts(&asked), Vec::<String>::new());
        assert_eq!(feed.known.accounts[0].limits[0].line, line);

        // The first account's limit was at another level: it was read again.
        feed.known.accounts[0].limits[0].used = Some(1.0);
        feed.limits(false, false).expect("the limits");
        let from = pacer_api::Moment(minutes(18));
        let id = feed.known.accounts[0].id.clone().expect("an account");
        let asked = charts(&asked);
        assert_eq!(asked.len(), 1, "{asked:?}");
        let path = format!("/v1/limits/readings?from={from}&account={id}&");
        assert!(asked[0].starts_with(&path), "{asked:?} is not {path}");
        // What was heard from then on comes again with the answer, and this daemon has none.
        assert_eq!(feed.known.accounts[0].limits[0].line, line[..2]);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_window_that_opens_is_told_everything_at_once_and_nothing_was_lost() {
        let (engine, asked, folder) = daemon("opens");
        let watched = Watched::default();
        let told = Arc::new(Mutex::new(Vec::new()));
        let kept = told.clone();
        follow(engine, watched.clone(), move |told: Told| {
            if let Ok(mut kept) = kept.lock() {
                kept.push(told.engine);
            }
        });
        let wait_for = |path: &str| {
            for _ in 0..200 {
                let asked = asked.lock().map(|asked| asked.clone()).unwrap_or_default();
                if asked.iter().any(|it| it.starts_with(path)) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            false
        };
        // It waits on `/v1/changes`, which says nothing: only the window can end that.
        assert!(wait_for("/v1/changes"));
        std::thread::sleep(Duration::from_millis(100));
        assert!(!taken(&asked).contains(&"/v1/settings".to_owned()));
        watched.set(true);
        assert!(
            wait_for("/v1/settings"),
            "a window opened and nothing was asked"
        );
        assert!(wait_for("/v1/changes"), "it does not listen again");
        let told = told.lock().map(|told| told.clone()).unwrap_or_default();
        assert!(told.len() >= 2, "{told:?}");
        assert!(
            told.iter().all(|state| *state == State::Answering),
            "{told:?}"
        );
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_daemon_without_changes_is_not_asked_without_end() {
        let (engine, asked, folder) = stub("nochanges");
        follow(engine, Watched::default(), |_| {});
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
        let watched = Watched::default();
        watched.set(true);
        let mut feed = Feed::new(engine, watched, |_| {});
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
