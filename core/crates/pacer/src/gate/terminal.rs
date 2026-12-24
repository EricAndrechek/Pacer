//! The commands as people and scripts start them: the screen, the clock, and what the
//! store knows.

use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use pacer_client::LastRead;
use pacer_domain::gate::{Live, Unread, Window};
use pacer_domain::{Fact, UtcMs};
use pacer_engine::limits::{Asked, Began, DefaultLogin, Limits, Owners, Session};
use pacer_engine::{Progress, State, Work};
use pacer_platform_native::{Locations, local_zone};
use pacer_ports::{Clock, Revision, SourceError, Store, StoreResult, Views, WriterRole};

use super::known::{Io, Known, Trouble};
use super::{Env, Exit, Task, answer, rotation, state_file};
use crate::clock::clock;
use crate::online::login_at;
use crate::open::{Pacer, locations};
use crate::{Failure, reports};

/// How often a wait looks whether there is anything new. Looking costs two small reads.
const GLANCE: i64 = 2_000;
/// One verdict asks several questions, and they are about one moment.
const MOMENT: i64 = 1_000;
const DAY: i64 = 24 * 60 * 60 * 1000;

pub fn run(task: Task, words: Vec<OsString>) -> u8 {
    if let Ok(places) = Locations::find()
        && let Err(refused) = crate::open::root_in_the_home_of_another(&places)
    {
        // Nothing is written, and nothing is judged: the work goes on.
        let _ = writeln!(
            io::stderr(),
            "pace: no Pacer to read — {} Proceeding ungated.",
            refused.message()
        );
        return 2;
    }
    let env = variables();
    let clock = clock();
    let UtcMs(now) = clock.now();
    // No window that can be slept to resets later.
    let zone = local_zone(UtcMs(now - DAY), UtcMs(now + 60 * DAY));
    let mut words = lexopt::Parser::from_args(words);
    let mut known = FromStore::new(clock.clone(), env.clone(), None);
    let mut io = Screen { clock };
    answer(task, &mut words, &env, &mut io, &mut known, &zone).0
}

/// `pacer mode`
pub fn mode(words: &[OsString]) -> Result<u8, Failure> {
    // It writes in that home too.
    locations()?;
    let mut io = Screen { clock: clock() };
    let Exit(code) = super::mode::answer(words, &variables(), &mut io);
    Ok(code)
}

/// `pacer feedback`
pub fn feedback(words: &[OsString]) -> Result<u8, Failure> {
    locations()?;
    let env = variables();
    let file = state_file(None, &env);
    let mut io = Screen { clock: clock() };
    let (pass_on, clean) = (&reports::feedback, &reports::clean);
    let Exit(code) = super::feedback::answer(words, &env, &mut io, &file, pass_on, clean);
    Ok(code)
}

fn variables() -> Env {
    let all = std::env::vars_os();
    all.filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .collect()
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

    #[cfg(unix)]
    fn parent(&self) -> Option<u32> {
        Some(std::os::unix::process::parent_id())
    }

    /// In short sleeps, each measured by the clock on the wall: a computer that was
    /// suspended sleeps on for what was left, and what it waited for can be long past.
    /// Past already when this begins, as after a sleep right after the look, it is not
    /// rested for at all.
    fn rest(&mut self, seconds: i64, or_at: Option<UtcMs>, news: &mut dyn FnMut() -> bool) {
        let UtcMs(began) = self.now();
        let mut until = began.saturating_add(seconds.saturating_mul(1000));
        if let Some(UtcMs(at)) = or_at {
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

pub struct FromStore {
    clock: Arc<dyn Clock>,
    env: Env,
    /// Opened when it is first needed: a verdict on file needs none of it.
    pacer: Option<Pacer>,
    /// When what is new was last looked for.
    looked: Option<UtcMs>,
    /// What was new then and is not stored yet, as far as this knows.
    waiting: Vec<Fact>,
    /// When the daemon saw each limit last, if there is one.
    last_read: Vec<LastRead>,
    /// Whose the limits are, at the moment that was asked about last.
    owners: Option<(UtcMs, Owners)>,
    seen: Option<Marks>,
    /// Something that the person at the terminal has to know, once.
    complaint: Option<String>,
}

impl FromStore {
    pub fn new(clock: Arc<dyn Clock>, env: Env, pacer: Option<Pacer>) -> Self {
        Self {
            clock,
            env,
            pacer,
            looked: None,
            waiting: vec![],
            last_read: vec![],
            owners: None,
            seen: None,
            complaint: None,
        }
    }

    fn open(&mut self) -> Result<&Pacer, Trouble> {
        if self.pacer.is_none() {
            let opened = Pacer::for_limits(self.clock.clone());
            self.pacer = Some(opened.map_err(|failure| silent(failure.message()))?);
        }
        self.pacer.as_ref().ok_or_else(|| silent("It is not open."))
    }

    /// Finds out what is new, once for each moment somebody asks about.
    ///
    /// Alone, it takes that in. While somebody else does, it does not wait for them: it
    /// reads what they have not stored yet where that lies. So no verdict is older than
    /// what was told before it was asked for, whatever becomes of them.
    fn catch_up(&mut self, now: UtcMs) -> Result<(), Trouble> {
        if self.looked.is_some_and(|at| is_one_moment(at, now)) {
            return Ok(());
        }
        let pacer = self.open()?;
        // Before reading, so that what comes meanwhile is news.
        let seen = marks(pacer);
        // A daemon remembers what it stored, and leaves out what says the same again. So
        // everything is for it to take. It is not hurried: what it has not stored is read where
        // it waits, below, and what it was sent of the limits it stores at once by itself. A
        // wait asks every few seconds, in each session, and each hurry was a write of all that
        // the agents had written meanwhile.
        let daemon = pacer.daemon_as_it_is();
        let last_read = match daemon {
            Some(_) => pacer_client::last_read(&pacer.data),
            None => vec![],
        };
        let taken = match daemon {
            Some(_) => Ok(false),
            None => take_in(pacer),
        };
        let mut complaint = taken.as_ref().err().map(|why| {
            format!("the latest limits could not be stored: {why}. They count all the same.")
        });
        let mut waiting = vec![];
        if taken != Ok(true) {
            match pacer.inbox.waiting() {
                Ok(facts) => waiting = facts,
                Err(why) => {
                    complaint = Some(format!(
                        "the latest limits could not be read: {why}. Judged by what was read \
                         before."
                    ));
                }
            }
        }
        if pacer.inbox.has_newer() {
            complaint.get_or_insert(
                "Pacer is older than its plugin for Claude Code, and cannot read what that says \
                 of the limits. Update Pacer."
                    .to_owned(),
            );
        }
        self.complaint = self.complaint.take().or(complaint);
        self.waiting = waiting;
        self.last_read = last_read;
        self.seen = Some(seen);
        self.looked = Some(now);
        self.owners = None;
        Ok(())
    }

    /// The program that runs this one for its session, if it says when it began (the plugin
    /// for agents does). Looked for each time: whose its login is can be heard later.
    fn began(&self, now: UtcMs) -> Option<Began> {
        let at = self.env.get("PACE_BEGAN")?.parse().ok().map(UtcMs)?;
        if !(UtcMs(0)..=now).contains(&at) {
            return None;
        }
        // A token in its environment is kept from what it starts, so that nothing here tells
        // whose that is. Only that there is one, which counts more than a file.
        let has_own = self.env.get("PACE_OWN_LOGIN").is_some();
        let pacer = self.pacer.as_ref().filter(|_| !has_own);
        let login = pacer.and_then(|pacer| login_at(pacer, &locations().ok()?, at));
        Some(Began { at, login })
    }

    fn ask<T>(
        &mut self,
        now: UtcMs,
        question: impl Fn(&Asked<'_>) -> StoreResult<T>,
    ) -> Result<T, Trouble> {
        let unread = |error| silent(&format!("The store cannot be read: {error}."));
        let heartbeat = rotation::read(&self.env, now);
        let known = self.owners.take();
        let known = known.filter(|(of, _)| is_one_moment(*of, now));
        let waiting = self.waiting.clone(); // seldom any
        let pacer = self.open()?;
        let agent = &pacer.agents[0].id;
        let (of, owners) = match known {
            Some(known) => known,
            None => {
                let owners = Owners::read(pacer.store.as_ref(), &waiting, agent, now);
                (now, owners.map_err(unread)?)
            }
        };
        let answer = question(&Asked {
            views: pacer.store.as_ref(),
            agent,
            here: pacer.store.id(),
            now,
            switched_to: heartbeat.as_ref().map(|beat| beat.active.as_str()),
            owners: &owners,
            began: None,
        });
        self.owners = Some((of, owners));
        answer.map_err(unread)
    }
}

/// Whether everything that is new is in the store now. An error says why it cannot be.
fn take_in(pacer: &Pacer) -> Result<bool, String> {
    pacer.renew_prices();
    // After an update the store may have to count everything anew before it takes
    // anything. That is not for a verdict to wait for: it does a part, and the next one
    // goes on there.
    let enough = AtomicBool::new(false);
    let work = Work {
        agents: &pacer.agents,
        writer: WriterRole::Command,
        changed: None,
        pushed: &[],
        patience: Duration::ZERO,
        looking: Duration::ZERO,
        stopping: &enough,
    };
    let fresh = pacer.engine().catch_up(&work, &mut |progress| {
        enough.fetch_or(progress == Progress::CountingAnew, Ordering::Relaxed);
    });
    match fresh.state {
        State::CaughtUp => {}
        State::Daemon | State::OtherCommand | State::Stopped => return Ok(false),
        State::NotStored(error) => return Err(error.to_string()),
    }
    for source in fresh.sources {
        match source.outcome {
            Ok(_) | Err(SourceError::Unavailable(_)) => {}
            Err(SourceError::Stopped) => return Ok(false),
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(true)
}

/// When a limit that did not move was read last is nothing that the store can tell, and nor is
/// what the daemon estimates of it since (L5).
fn look_again(window: &mut Window, last_read: &[LastRead], now: UtcMs) {
    let is_it = |read: &&LastRead| {
        let account = read.account.as_deref().unwrap_or_default();
        // What waits to be taken in can have moved it since.
        let is_level = (read.used_percent - window.percent).abs() < 1e-6;
        window.is(account, &read.identity) && is_level
    };
    let Some(read) = last_read.iter().find(is_it) else {
        return;
    };
    window.read_ago = window.read_ago.map(|ago| ago.min(read.seconds_ago));
    if let Some(live) = &read.live {
        let live_now = Live {
            reading: window.percent,
            estimate: live.is_estimate.then_some(live.percent),
            basis: live.basis.clone(),
            age: (now.0 - live.as_of.0.0).div_euclid(1000).max(0),
        };
        window.judge_live(live_now, live.whole);
    }
}

fn is_one_moment(before: UtcMs, now: UtcMs) -> bool {
    (0..MOMENT).contains(&(now.0 - before.0))
}

fn marks(pacer: &Pacer) -> Marks {
    let inbox = fs::metadata(pacer.inbox.folder()).and_then(|about| about.modified());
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
        let mut limits = self.ask(now, |asked| asked.limits())?;
        for window in &mut limits.windows {
            look_again(window, &self.last_read, now);
        }
        Ok(limits)
    }

    fn session(&mut self, id: &str, now: UtcMs) -> Option<Session> {
        self.catch_up(now).ok()?;
        let began = self.began(now);
        let began = began.as_ref();
        let session = |asked: &Asked<'_>| Asked { began, ..*asked }.session(id);
        self.ask(now, session).ok()?
    }

    fn default_login(&mut self, now: UtcMs) -> Option<DefaultLogin> {
        self.ask(now, |asked| Ok(asked.default_login())).ok()?
    }

    fn profile(&mut self, folder: &str) -> Option<String> {
        let now = self.clock.now();
        let folder = folder.trim_end_matches('/');
        // Named or not, it is where the ordinary login is.
        let home = locations().ok()?.home;
        if Path::new(folder) == home.join(".claude") {
            return Some(self.default_login(now)?.account);
        }
        self.ask(now, |asked| Ok(asked.login_of_folder(folder)))
            .ok()?
    }

    fn has_news(&mut self) -> bool {
        let now = self.pacer.as_ref().map(marks);
        now.is_some() && now != self.seen
    }

    fn complaint(&mut self) -> Option<String> {
        self.complaint.take()
    }

    fn nothing_read(&self) -> String {
        let inbox = self.pacer.as_ref().map(|pacer| pacer.inbox.folder());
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
