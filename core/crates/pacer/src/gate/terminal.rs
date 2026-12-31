//! The commands as people and scripts start them: the screen, the clock, and what the
//! store knows.

use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use pacer_client::LastRead;
use pacer_domain::gate::{Live, Unread, Window};
use pacer_domain::{AccountLink, Fact, UtcMs, WriterId};
use pacer_engine::limits::{Asked, Began, DefaultLogin, Limits, Owners, Session};
use pacer_engine::{Progress, State, Work};
use pacer_platform_native::{Locations, local_zone};
use pacer_ports::{Clock, Revision, SourceError, Store, StoreResult, WriterRole};
use pacer_source_claude::Inbox;
use pacer_store_sqlite::LimitsMark;

use super::known::{Io, Known, SpareFolders, Trouble};
use super::look::{Asks, FromDaemon, may_ask, program_in, spare_folders};
use super::newer::Newer;
use super::{Env, Exit, Task, answer, rotation, state_file};
use crate::clock::clock;
use crate::online::login_at;
use crate::open::{Pacer, locations};
use crate::{Failure, reports, settings_file};

/// How often a wait looks whether there is anything new. Looking costs one small read, or two.
const GLANCE: i64 = 2_000;
/// One verdict asks several questions, and they are about one moment.
const MOMENT: i64 = 1_000;
const DAY: i64 = 24 * 60 * 60 * 1000;

pub fn run(task: Task, words: Vec<OsString>) -> u8 {
    let places = Locations::find();
    if let Ok(places) = &places
        && let Err(refused) = crate::open::root_in_the_home_of_another(places)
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
    let mut io = Screen {
        clock: clock.clone(),
        is_given: crate::clock::is_given(),
    };
    let asked = Started {
        places: places.ok(),
        env,
        clock,
    };
    judge(task, words, asked, &mut io, Asks::AtTheSocket)
}

/// What a command is started with: where everything is, its variables and its clock.
pub(super) struct Started {
    pub places: Option<Locations>,
    pub env: Env,
    pub clock: Arc<dyn Clock>,
}

/// Answers `task` with `words`, on `io`. The same wherever it runs: as a program of its own,
/// or in the daemon for the small program that handed it on, which says what it was started
/// with ([`super::handed`]).
pub(super) fn judge(
    task: Task,
    words: Vec<OsString>,
    started: Started,
    io: &mut dyn Io,
    asks: Asks<'_>,
) -> u8 {
    let Started { places, env, clock } = started;
    let UtcMs(now) = clock.now();
    // No window that can be slept to resets later.
    let zone = local_zone(UtcMs(now - DAY), UtcMs(now + 60 * DAY));
    let mut words = lexopt::Parser::from_args(words);
    // The daemon is asked first, where one may answer: it has the store open, and this then
    // opens none.
    let is_long = task == Task::Wait && matches!(asks, Asks::AtTheSocket) && may_ask();
    let newer = is_long.then(Newer::at_the_start).flatten();
    let newer = newer.zip(places.as_ref().map(|places| places.data.clone()));
    let daemon = places.and_then(|places| {
        FromDaemon::new(clock.clone(), env.clone(), places.data, &places.home, asks)
    });
    let mut known = Either {
        daemon,
        newer,
        store: FromStore::new(clock, env.clone(), None),
        by_store: false,
        stood_in: false,
        inbox: None,
    };
    answer(task, &mut words, &env, io, &mut known, &zone).0
}

/// `pacer mode`
pub fn mode(words: &[OsString]) -> Result<u8, Failure> {
    // It writes in that home too.
    locations()?;
    let mut io = Screen::new();
    let Exit(code) = super::mode::answer(words, &variables(), &mut io);
    Ok(code)
}

/// `pacer feedback`
pub fn feedback(words: &[OsString]) -> Result<u8, Failure> {
    locations()?;
    let env = variables();
    let file = state_file(None, &env);
    let mut io = Screen::new();
    let (pass_on, clean) = (&reports::feedback, &reports::clean);
    let Exit(code) = super::feedback::answer(words, &env, &mut io, &file, pass_on, clean);
    Ok(code)
}

fn variables() -> Env {
    variables_of(std::env::vars_os())
}

/// Those that can be read: one that is no text is as if it were not set. Of a name that is
/// there twice, the first, as `getenv` finds it and with it every other part of this program
/// (`Locations`), and the small program that hands its variables on.
pub(super) fn variables_of(all: impl IntoIterator<Item = (OsString, OsString)>) -> Env {
    let mut env = Env::default();
    let mut seen = std::collections::BTreeSet::new();
    for (name, value) in all {
        if seen.insert(name.clone())
            && let (Ok(name), Ok(value)) = (name.into_string(), value.into_string())
        {
            env.0.insert(name, value);
        }
    }
    env
}

struct Screen {
    clock: Arc<dyn Clock>,
    /// A test gives the time ([`crate::clock::is_given`]).
    is_given: bool,
}

impl Screen {
    fn new() -> Self {
        Self {
            clock: clock(),
            is_given: crate::clock::is_given(),
        }
    }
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

    fn folder(&self) -> Option<String> {
        text(std::env::current_dir().ok()?)
    }

    fn without_links(&self, path: &str) -> Option<String> {
        text(fs::canonicalize(path).ok()?)
    }

    #[cfg(unix)]
    fn go_on_as(&mut self, program: &Path, variable: (&str, &str)) -> Option<Exit> {
        // Whatever stood in the way, this one goes on.
        let _ = pacer_platform_native::go_on_as(program, variable);
        None
    }

    #[cfg(unix)]
    fn parent(&self) -> Option<u32> {
        Some(std::os::unix::process::parent_id())
    }

    /// In short sleeps, each measured by the clock on the wall: a computer that was
    /// suspended sleeps on for what was left, and what it waited for can be long past.
    /// Past already when this begins, as after a sleep right after the look, it is not
    /// rested for at all.
    ///
    /// There is a wait in every session, and they hear the same news in the same 2 s: at the
    /// same pace from there on, all of them would look together for good, and at a reset all
    /// would let their sessions go on in one instant. So each rests up to a quarter less than
    /// it was asked to, and up to 2 s past the moment it waits for, by a share of its own.
    ///
    /// Where the daemon tells of news there are no short sleeps: this one sleeps until the
    /// daemon answers, which is when there is news or when the time is up by the clock on
    /// the wall, as the daemon measures it in short sleeps for all who wait.
    fn rest(&mut self, seconds: i64, or_at: Option<UtcMs>, known: &mut dyn Known) {
        rest(self.clock.as_ref(), self.is_given, seconds, or_at, known);
    }
}

/// A path that is text. One that is not is in no folder that a setting names.
fn text(path: PathBuf) -> Option<String> {
    path.into_os_string().into_string().ok()
}

/// [`Io::rest`], by `clock`. `is_given`: a test gives the time.
pub(super) fn rest(
    clock: &dyn Clock,
    is_given: bool,
    seconds: i64,
    or_at: Option<UtcMs>,
    known: &mut dyn Known,
) {
    let UtcMs(began) = clock.now();
    let until = rests_until(began, seconds, or_at, own_share(is_given));
    // Where a test gives the time, nothing waits by another clock.
    let mut is_told = !is_given;
    loop {
        let UtcMs(now) = clock.now();
        // A clock set back must not make it longer.
        if now >= until || now < began {
            return;
        }
        let left = until - now;
        if is_told {
            match known.news_within(left) {
                Some(true) => return,
                // The time is up, or the longest that the daemon lets anyone wait. One
                // that answers sooner with nothing new is not asked again in a row.
                Some(false) => {
                    is_told = clock.now().0 - now >= left.min(GLANCE);
                    continue;
                }
                None => is_told = false,
            }
        }
        let left = left.min(GLANCE);
        clock.sleep(Duration::from_millis(left.unsigned_abs()));
        if known.has_news() {
            return;
        }
    }
}

/// When a rest of `seconds` that began at `began` is over, with `or_at` the moment it waits
/// for: up to a quarter sooner than asked, and up to 2 s past that moment, by so many
/// thousandths (`share`). A moment that is past already is not waited past.
fn rests_until(began: i64, seconds: i64, or_at: Option<UtcMs>, share: i64) -> i64 {
    let rest = seconds.saturating_mul(1000);
    let mut until = began.saturating_add(rest - (rest / 4_000).saturating_mul(share));
    if let Some(UtcMs(at)) = or_at {
        let later = if at > began { GLANCE * share / 1000 } else { 0 };
        until = until.min(at.saturating_add(later));
    }
    until
}

/// So many thousandths, by the number of this process: every wait has another. None where a
/// test gives the time: what it recorded comes at the moment it says.
fn own_share(is_given: bool) -> i64 {
    if is_given {
        return 0;
    }
    let number = u64::from(super::process_id()).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    i64::try_from((number >> 40) % 1000).unwrap_or(0)
}

/// What tells that there may be more to know of the limits than at the last look: when the
/// inbox last changed, where no daemon takes what comes there, and what the store has of limits
/// and logins. Not all that the store has: nearly all that is ever written there is requests,
/// several a second while agents work, and a wait in every session read everything again for
/// each.
type Marks = (Option<SystemTime>, Option<LimitsMark>);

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
    /// What the store says of who is signed in where, read once for as long as nothing is
    /// written there: whose the limits are needs it, and which login the machine is on needs
    /// nothing else. See [`links_now`].
    links: Option<Links>,
    seen: Option<Marks>,
    /// A daemon answered at the last look. It takes what comes to the inbox, and stores what
    /// says something new.
    daemon_takes: bool,
    /// Where the daemon that answered then keeps the file that paused sessions wait on.
    room_file: Option<String>,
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
            links: None,
            seen: None,
            daemon_takes: false,
            room_file: None,
            complaint: None,
        }
    }

    /// The store is not asked for a while, as a daemon answers again: nothing of it stays.
    fn close(&mut self) {
        *self = Self::new(self.clock.clone(), self.env.clone(), None);
        pacer_platform_native::memory::give_back();
    }

    /// The store's mark of now as the daemon would say it ([`SqliteStore::limits_mark`]), for
    /// who was told the last one by a daemon that does not say this one. `None` where the
    /// store cannot tell either.
    ///
    /// [`SqliteStore::limits_mark`]: pacer_store_sqlite::SqliteStore::limits_mark
    fn mark(&mut self) -> Option<String> {
        let now = self.clock.now();
        let mark = self.open().ok()?.store.limits_mark(now).ok()?;
        Some(mark.to_string())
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
        // A daemon remembers what it stored, and leaves out what says the same again. So
        // everything is for it to take. It is not hurried: what it has not stored is read where
        // it waits, below, and what it was sent of the limits it stores at once by itself. A
        // wait asks every few seconds, in each session, and each hurry was a write of all that
        // the agents had written meanwhile.
        let daemon = pacer.daemon_as_it_is();
        let daemon_takes = daemon.is_some();
        let room_file = daemon.as_ref().and_then(|about| about.room_file.clone());
        // Before reading, so that what comes meanwhile is news.
        let seen = marks(pacer, daemon_takes, now);
        let last_read = match daemon {
            Some(_) => pacer_client::last_read(&pacer.data),
            None => vec![],
        };
        let taken = match daemon {
            Some(_) => Ok(false),
            None => take_in(pacer),
        };
        let complaint = taken.as_ref().err().map(|why| {
            format!("the latest limits could not be stored: {why}. They count all the same.")
        });
        let (waiting, complaint) = waiting_in(&pacer.inbox, taken != Ok(true), complaint);
        self.complaint = self.complaint.take().or(complaint);
        self.waiting = waiting;
        self.last_read = last_read;
        self.seen = Some(seen);
        self.daemon_takes = daemon_takes;
        self.room_file = room_file;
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

    /// Whether the session that asks has a login of its own, by a token or by its folder.
    fn has_own(&self) -> bool {
        let is_other = |folder: &str| {
            let ordinary = locations().map(|here| here.home.join(".claude"));
            ordinary.is_ok_and(|ordinary| Path::new(folder.trim_end_matches('/')) != ordinary)
        };
        self.env.get("PACE_OWN_LOGIN").is_some()
            || self.env.get("CLAUDE_CONFIG_DIR").is_some_and(is_other)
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
        let links = self.links.take();
        let waiting = self.waiting.clone(); // seldom any
        let pacer = self.open()?;
        let agent = &pacer.agents[0].id;
        let (of, owners, links) = match known {
            Some((of, owners)) => (of, owners, links),
            None => {
                let store = pacer.store.as_ref();
                let links = links_now(store, links).map_err(unread)?;
                let owners = Owners::read_with(store, &links.1, &waiting, agent, now);
                (now, owners.map_err(unread)?, Some(links))
            }
        };
        let answer = question(&Asked {
            views: pacer.store.as_ref(),
            agent,
            marks: &pacer_source_claude::helper_marks(),
            here: pacer.store.id(),
            now,
            switched_to: heartbeat.as_ref().map(|beat| beat.active.as_str()),
            owners: &owners,
            began: None,
            has_own: false,
        });
        self.owners = Some((of, owners));
        self.links = links;
        answer.map_err(unread)
    }

    /// Asks what the links to accounts alone tell: which login the machine or a folder is on.
    /// It reads them, if something was written since it last did, and nothing of the limits,
    /// which are thousands of readings. `pacer status` asks only this, for every reader of a
    /// verdict on file.
    fn ask_of_logins<T>(
        &mut self,
        now: UtcMs,
        question: impl Fn(&Owners, &WriterId) -> Option<T>,
    ) -> Option<T> {
        let links = self.links.take();
        let waiting = self.waiting.clone(); // seldom any
        let pacer = self.open().ok()?;
        let links = links_now(pacer.store.as_ref(), links).ok()?;
        let logins = Owners::of_logins(&links.1, &waiting, &pacer.agents[0].id, now);
        let answer = question(&logins, pacer.store.id());
        self.links = Some(links);
        answer
    }
}

/// What was told of the limits and is not stored yet, which is `read` unless all of it was
/// just taken in, and what somebody has to know of it: `complaint`, or what is wrong here.
pub(super) fn waiting_in(
    inbox: &Inbox,
    read: bool,
    mut complaint: Option<String>,
) -> (Vec<Fact>, Option<String>) {
    let mut waiting = vec![];
    if read {
        match inbox.waiting() {
            Ok(facts) => waiting = facts,
            Err(why) => {
                complaint = Some(format!(
                    "the latest limits could not be read: {why}. Judged by what was read before."
                ));
            }
        }
    }
    if inbox.has_newer() {
        complaint.get_or_insert(
            "Pacer is older than its plugin for Claude Code, and cannot read what that says of \
             the limits. Update Pacer."
                .to_owned(),
        );
    }
    (waiting, complaint)
}

/// Every link to an account that the store has, and the revision it had them at.
type Links = (Revision, Vec<AccountLink>);

/// The links as the store has them now: those that were `kept`, where nothing was written
/// since they were read, which one small read tells. Only a write changes them, and no clock:
/// [`pacer_ports::Views::account_links`] gives all of them whatever their dates, and who asks
/// leaves out those after the moment it asks about ([`Owners`]).
///
/// They were kept for the questions of one moment, a second. One verdict asks several, and on
/// a busy machine more than a second passes between two of them: each then read every link
/// again, hundreds of thousands of steps of a large store for each question.
fn links_now(store: &dyn Store, kept: Option<Links>) -> StoreResult<Links> {
    match kept {
        Some(kept) if kept.0 == store.revision()? => Ok(kept),
        _ => {
            let read = store.account_links()?;
            Ok((read.as_of, read.value))
        }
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
pub(super) fn look_again(window: &mut Window, last_read: &[LastRead], now: UtcMs) {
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

pub(super) fn is_one_moment(before: UtcMs, now: UtcMs) -> bool {
    (0..MOMENT).contains(&(now.0 - before.0))
}

/// With a daemon the store alone tells: it takes what comes to the inbox within seconds and
/// stores what says something new, and the folder changes with every message of every session,
/// most of which say again what was said. Should it stop, the next look at the `--interval`
/// finds that, reads what waits, and the folder counts from then on.
fn marks(pacer: &Pacer, daemon_takes: bool, now: UtcMs) -> Marks {
    let folder = (!daemon_takes).then(|| fs::metadata(pacer.inbox.folder()));
    let inbox = folder.and_then(|about| about.and_then(|about| about.modified()).ok());
    (inbox, pacer.store.limits_mark(now).ok())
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
        let has_own = self.has_own();
        let session = |asked: &Asked<'_>| {
            let its = Asked {
                began,
                has_own,
                ..*asked
            };
            its.session(id)
        };
        let mut session = self.ask(now, session).ok()??;
        // With no daemon nobody stores what a session asks, so what it was last seen on can be of
        // any time, and no request would tell otherwise in a moment (W4).
        if !self.daemon_takes {
            (session.last_model, session.own_model) = (None, None);
        }
        Some(session)
    }

    fn default_login(&mut self, now: UtcMs) -> Option<DefaultLogin> {
        self.ask_of_logins(now, Owners::default_login)
    }

    fn profile(&mut self, folder: &str) -> Option<String> {
        let now = self.clock.now();
        let folder = folder.trim_end_matches('/');
        // Named or not, it is where the ordinary login is.
        let home = locations().ok()?.home;
        if Path::new(folder) == home.join(".claude") {
            return Some(self.default_login(now)?.account);
        }
        self.ask_of_logins(now, |logins, here| logins.of_folder(here, folder))
    }

    /// Without a store, as the settings file has them: a store that cannot be read must not let
    /// work go on that somebody holds back.
    fn spare_folders(&mut self, id: Option<&str>, _: UtcMs) -> Option<SpareFolders> {
        let of_store = self.open().ok().and_then(|pacer| {
            let agent = &pacer.agents[0].id;
            spare_folders(pacer.store.as_ref(), agent, id).ok()
        });
        of_store.or_else(|| {
            let folders = settings_file::spare_folders(&locations().ok()?)?;
            Some(SpareFolders {
                folders,
                began_in: None,
                by_file: true,
            })
        })
    }

    fn has_news(&mut self) -> bool {
        let pacer = self.pacer.as_ref();
        let now = pacer.map(|pacer| marks(pacer, self.daemon_takes, self.clock.now()));
        now.is_some() && now != self.seen
    }

    fn stores_requests(&self) -> bool {
        self.daemon_takes
    }

    fn let_go(&mut self) {
        // Whose the limits are is thousands of readings, and the next look reads them anew.
        self.owners = None;
        self.links = None;
        if let Some(pacer) = &self.pacer {
            pacer.store.rest();
        }
        pacer_platform_native::memory::give_back();
    }

    fn complaint(&mut self) -> Option<String> {
        self.complaint.take()
    }

    fn room_file(&self) -> Option<String> {
        self.room_file.clone()
    }

    fn nothing_read(&self) -> String {
        nothing_read_in(self.pacer.as_ref().map(|pacer| pacer.inbox.folder()))
    }
}

/// `inbox` is where what Claude Code tells of the limits is left for Pacer, if anyone looked.
fn nothing_read_in(inbox: Option<&Path>) -> String {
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

/// What Pacer knows, from the daemon where one answers and from the store where none does:
/// an older daemon, one that hangs, and none at all are the same, and then everything is as
/// it was before a daemon could be asked.
struct Either<'a> {
    daemon: Option<FromDaemon<'a>>,
    /// For a wait: how it finds the build that took the place of this one, and the folder of the
    /// daemon to ask, also where that daemon is asked for no look.
    newer: Option<(Newer, PathBuf)>,
    store: FromStore,
    /// The store told of the limits at the last look, as no daemon did.
    by_store: bool,
    /// The store was opened for something that the daemon did not say in time, and is not
    /// needed once it answers again.
    stood_in: bool,
    /// When anything was last left in the inbox, as of the last look that the daemon answered.
    inbox: Option<SystemTime>,
}

impl<'a> Either<'a> {
    /// The daemon, unless the last look found that it does not answer.
    fn daemon(&mut self) -> Option<&mut FromDaemon<'a>> {
        self.daemon.as_mut().filter(|_| !self.by_store)
    }

    /// When anything was last left where Claude Code tells of the limits, or taken from there.
    fn inbox_changed(&self) -> Option<SystemTime> {
        let inbox = self.daemon.as_ref()?.inbox();
        fs::metadata(inbox).and_then(|about| about.modified()).ok()
    }
}

impl Known for Either<'_> {
    fn limits(&mut self, now: UtcMs) -> Result<Limits, Trouble> {
        let told = self.daemon.as_mut().and_then(|daemon| daemon.limits(now));
        if let Some(limits) = told {
            // What it was told of, and what it was not: what comes after is news of it.
            self.inbox = self.inbox_changed();
            // It answers again: the store that stood in for it can go.
            let by_store = std::mem::take(&mut self.by_store);
            if std::mem::take(&mut self.stood_in) || by_store {
                self.store.close();
            }
            return Ok(limits);
        }
        self.by_store = true;
        self.store.limits(now)
    }

    fn session(&mut self, id: &str, now: UtcMs) -> Option<Session> {
        match self.daemon().and_then(|daemon| daemon.session(id, now)) {
            Some(session) => session,
            None => self.store.session(id, now),
        }
    }

    fn default_login(&mut self, now: UtcMs) -> Option<DefaultLogin> {
        match self.daemon().and_then(|daemon| daemon.default_login(now)) {
            Some(login) => login,
            None => self.store.default_login(now),
        }
    }

    fn spare_folders(&mut self, id: Option<&str>, now: UtcMs) -> Option<SpareFolders> {
        let told = self.daemon().and_then(|it| it.spare_folders(id, now));
        told.or_else(|| self.store.spare_folders(id, now))
    }

    fn profile(&mut self, folder: &str) -> Option<String> {
        match self.daemon().and_then(|daemon| daemon.profile(folder)) {
            Some(login) => login,
            None => self.store.profile(folder),
        }
    }

    fn has_news(&mut self) -> bool {
        let Some(daemon) = self.daemon() else {
            return self.store.has_news();
        };
        if let Some(news) = daemon.has_news() {
            return news;
        }
        // It does not say in time, as while it is busy, or it is gone: the store says, as it
        // says everything else then. Taken for news, every command that waits looked at once
        // whenever the daemon took a moment longer, and each look after that came as much
        // sooner. Should it be gone, the next look at the `--interval` finds that, as ever.
        // What it is told meanwhile it does not store: that is seen where it is left, as
        // where no daemon runs.
        let seen = daemon.seen().map(str::to_owned);
        self.stood_in = true;
        if self.inbox_changed() != self.inbox {
            return true;
        }
        let now = self.store.mark();
        now.is_none() || now != seen
    }

    fn news_within(&mut self, most: i64) -> Option<bool> {
        self.daemon()?.news_within(most)
    }

    fn newer(&mut self) -> Option<PathBuf> {
        let (newer, data) = self.newer.as_mut()?;
        let found = newer.found(|| program_in(data))?;
        // Nothing of this program may stay open.
        self.store.close();
        Some(found)
    }

    fn stores_requests(&self) -> bool {
        (self.daemon.is_some() && !self.by_store) || self.store.stores_requests()
    }

    fn let_go(&mut self) {
        if let Some(daemon) = &mut self.daemon {
            daemon.let_go();
        }
        self.store.let_go();
    }

    fn complaint(&mut self) -> Option<String> {
        let told = self.daemon.as_mut().and_then(FromDaemon::complaint);
        told.or_else(|| self.store.complaint())
    }

    fn room_file(&self) -> Option<String> {
        match self.daemon.as_ref().filter(|_| !self.by_store) {
            Some(daemon) => daemon.room_file(),
            None => self.store.room_file(),
        }
    }

    fn nothing_read(&self) -> String {
        match self.daemon.as_ref().filter(|_| !self.by_store) {
            Some(daemon) => nothing_read_in(Some(&daemon.inbox())),
            None => self.store.nothing_read(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Many waits spread out: each rests between three quarters of its interval and all of it,
    /// and looks within 2 s after the reset it waits for, never before it. With no share, as
    /// where a test gives the time, a rest is what was asked for to the millisecond.
    #[test]
    fn a_rest_is_spread_by_a_share_and_never_ends_before_a_reset() {
        let began = 1_000_000;
        assert_eq!(rests_until(began, 15, None, 0), began + 15_000);
        let reset = Some(UtcMs(began + 4_000));
        assert_eq!(rests_until(began, 15, reset, 0), began + 4_000);
        for share in [1, 250, 500, 999] {
            let until = rests_until(began, 15, None, share);
            assert!((began + 11_250..began + 15_000).contains(&until), "{until}");
            let until = rests_until(began, 15, reset, share);
            assert!((began + 4_000..began + 6_000).contains(&until), "{until}");
        }
        // Two processes do not rest alike.
        assert_ne!(
            rests_until(began, 15, None, 250),
            rests_until(began, 15, None, 500)
        );
        // A reset that is past is not waited past.
        let past = Some(UtcMs(began - 1));
        assert_eq!(rests_until(began, 15, past, 999), began - 1);
    }
}
