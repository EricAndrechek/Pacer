//! The one who sends: a thread of the daemon that has nothing to do with the rest of it,
//! not even the store. So it can tell that the store cannot be used.

use std::fs::File;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;
use std::{io, thread};

use pacer_domain::{Day, UtcMs};
use pacer_engine::missing::{Missing, What};
use pacer_engine::{Freshness, State};
use pacer_online::Https;
use pacer_platform_native::files::make_folder;
use pacer_platform_native::process::{Stopwatch, memory, random};
use pacer_platform_native::{Locations, SystemClock};
use pacer_ports::{Clock, Pass, Topic};
use pacer_reports::consent::Consent;
use pacer_reports::daily::Daily;
use pacer_reports::problem::Problem;
use pacer_reports::reporter::{
    Knows, Reporter, SETTLING_MS, Teller, is_falling_over, only_one, started,
};
use pacer_reports::state::Kept;
use pacer_reports::tally::Tally;
use pacer_reports::words::Timed;

use super::day::Asked;
use super::{folder, off_by_variable, problem, store_failed, switches, teller, trial_panic};
use crate::open::{Pacer, trial};
use crate::usage;

/// From one look at whether there is something to send to the next.
const GLANCE: Duration = Duration::from_secs(60);

/// For what is to be sent before anything else is done.
const FIRST: Duration = Duration::from_secs(10);

/// A look for what is new that takes this many glances does not end any more.
const STUCK: u64 = 30;
/// And one that takes this long is slow. Not the first, which can have years to read.
const SLOW_MS: u64 = 60_000;

/// What the daemon tells the one who sends. Does nothing where nothing can be sent.
pub struct Telling(Option<Arc<Known>>);

struct Known {
    tally: Mutex<Tally>,
    work: Mutex<Work>,
    asked: OnceLock<Asked>,
}

/// Taking in what is new.
#[derive(Default)]
struct Work {
    began: Option<Stopwatch>,
    /// How many glances ago that was.
    glances: u64,
    /// How many times it was done, and how many are the first of all.
    done: usize,
    first: usize,
}

impl Telling {
    /// Called before anything else that the daemon does, as that can fail. Says one
    /// sentence if anything is going to be sent.
    pub fn start(here: &Locations, say: fn(&str)) -> Self {
        match Self::try_start(here, say) {
            Ok(telling) => telling,
            Err(error) => {
                say(&format!(
                    "Neither crashes nor how Pacer is used can be told: {error}."
                ));
                Self(None)
            }
        }
    }

    fn try_start(here: &Locations, say: fn(&str)) -> io::Result<Self> {
        let folder = folder(here);
        let Some(teller) = teller(here).filter(|teller| !teller.to.is_nowhere()) else {
            return Ok(Self(None));
        };
        let kept = Kept::new(folder.clone());
        if off_by_variable().is_some() {
            if folder.is_dir() {
                kept.take(Consent::NONE, SystemClock.now(), random)?;
            }
            return Ok(Self(None));
        }
        make_folder(&folder)?;
        // Another daemon for this folder, and this one will not get far.
        let Some(only) = only_one(&folder)? else {
            return Ok(Self(None));
        };
        if !teller.to.of(switches(&folder)).is_none() {
            say(
                "This daemon tells Pacer's makers of crashes and how Pacer is used. `pacer \
                 telemetry` says what, and turns it off.",
            );
        }
        let known = Arc::new(Known {
            tally: Mutex::new(started()),
            work: Mutex::default(),
            asked: OnceLock::new(),
        });
        let is_falling_over = is_falling_over(&folder);
        let (tell, told) = channel();
        let sending = Arc::clone(&known);
        let thread = thread::Builder::new().name("reports".to_owned());
        thread.spawn(move || sending.send(teller, kept, &only, &tell, say))?;
        if is_falling_over {
            let _ = told.recv_timeout(FIRST);
        }
        Ok(Self(Some(known)))
    }

    /// The store is open, so that there is something to say of how Pacer is used.
    pub fn knows(&self, pacer: &Pacer) {
        if let Some(known) = &self.0 {
            let sources = pacer.agents.iter().map(|agent| agent.sources.len());
            known.work().first = sources.sum();
            if let Some(asked) = Asked::new(pacer.store.clone()) {
                let _ = known.asked.set(asked);
            }
        }
    }

    /// Called before something is taken in.
    pub fn before(&self) {
        trial_panic("main");
        if let Some(known) = &self.0 {
            let mut work = known.work();
            work.began = Some(Stopwatch::start());
            work.glances = 0;
        }
    }

    /// And after that.
    pub fn after(&self, fresh: &Freshness) {
        if let Some(known) = &self.0 {
            known.looked(fresh);
        }
    }
}

impl Known {
    fn work(&self) -> MutexGuard<'_, Work> {
        self.work.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn tally(&self) -> MutexGuard<'_, Tally> {
        self.tally.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn looked(&self, fresh: &Freshness) {
        let mut work = self.work();
        let took = work.began.take().map_or(0, |began| began.ms());
        let is_first = work.done < work.first;
        match &fresh.state {
            State::CaughtUp => work.done += 1,
            State::NotStored(why) => return store_failed(why),
            // Nothing was done.
            State::Daemon | State::OtherCommand | State::Stopped => return,
        }
        drop(work);
        let what = if is_first { "first-look" } else { "catch-up" };
        self.tally().time(Timed::of(what), took);
        if took > SLOW_MS && !is_first {
            problem(Problem::Slow {
                seconds: (took / 1000).next_power_of_two(),
            });
        }
        let mut all = Pass::default();
        for source in &fresh.sources {
            if let Ok(pass) = &source.outcome {
                all += pass.clone();
            }
        }
        // The store has it of all transcripts, also of those that a command took in.
        let is_news = is_first || fresh.news.topics.contains(&Topic::Gaps);
        let asked = self.asked.get().filter(|_| is_news);
        let missing = asked.and_then(Asked::missing).unwrap_or_default();
        not_understood(&all, &missing)
            .into_iter()
            .flatten()
            .for_each(problem);
    }

    fn send(
        &self,
        teller: Teller,
        kept: Kept,
        _only: &File,
        first: &Sender<()>,
        say: fn(&str),
    ) -> ! {
        // Both services see this name, and the site counts programs by it.
        let post = Https::new(concat!("Pacer/", env!("CARGO_PKG_VERSION")));
        let ms = trial("GLANCE_MS").and_then(|ms| ms.parse().ok());
        let mut reporter = Reporter {
            teller,
            kept,
            clock: &SystemClock,
            post: &post,
            random,
            knows: self,
            settling_ms: ms.unwrap_or(SETTLING_MS),
            written: None,
        };
        let glance = ms.and_then(|ms| u64::try_from(ms).ok());
        let glance = glance.map_or(GLANCE, Duration::from_millis);
        let mut said = false;
        loop {
            if let Err(error) = reporter.look()
                && !said
            {
                said = true;
                let why = error.kind();
                say(&format!(
                    "Neither crashes nor how Pacer is used can be told at the moment: {why}."
                ));
            }
            let _ = first.send(());
            trial_panic("reports");
            SystemClock.sleep(glance);
            self.is_stuck();
        }
    }

    fn is_stuck(&self) {
        let mut work = self.work();
        if work.began.is_none() {
            return;
        }
        work.glances += 1;
        let (glances, is_first) = (work.glances, work.done < work.first);
        drop(work);
        // Years of work on a slow disk take their time.
        let most = if is_first { 4 * STUCK } else { STUCK };
        if glances >= most {
            problem(Problem::Stuck { minutes: glances });
        }
    }
}

/// What was written and not understood: of `pass` what is in no transcript, as messages are,
/// and of `missing` what is.
fn not_understood(pass: &Pass, missing: &Missing) -> [Option<Problem>; 3] {
    let (mut names, mut lines) = (pass.uncounted.clone(), pass.skipped);
    let (mut of_names, mut of_lines) = (None, None);
    for unknown in &missing.unknown {
        let client = unknown.clients.last().map(String::as_str);
        match &unknown.what {
            What::Tokens(more) => {
                names.extend(more.iter().cloned());
                of_names = client;
            }
            // By their names nothing was used, and doctor says no more either.
            What::Numbers(_) => {}
            What::Lines { .. } => {
                lines += unknown.lines.lines;
                of_lines = client;
            }
        }
    }
    [
        Problem::fields(&pass.drift),
        Problem::uncounted(&names, of_names),
        Problem::unreadable(lines, pass.unread, of_lines),
    ]
}

impl Knows for Known {
    fn today(&self, now: UtcMs) -> Day {
        usage::zone(now).day_of(now)
    }

    fn counted(&self) -> Tally {
        let mut tally = std::mem::take(&mut *self.tally());
        tally.memory = memory();
        tally
    }

    fn daily(&self, day: Day) -> Option<Daily> {
        let work = self.work();
        let is_complete = work.done >= work.first;
        drop(work);
        self.asked.get().filter(|_| is_complete)?.day(day)
    }
}
