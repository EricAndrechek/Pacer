//! Looks: all that a command of this computer needs to judge the limits, in one answer
//! (`/v1/look`, `core/docs/api.md`). Every session has such a command waiting, and each of
//! them read the store itself for every look: megabytes of it open in each, all at once
//! whenever a limit was read.
//!
//! One that says what it saw last (`since`) and how long it has (`for`) is answered when
//! there is news of the limits, or when its time is up. Until then nothing holds its
//! connection but a list: one thread has all of them, and no thread waits for each.

use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use pacer_domain::UtcMs;
use pacer_ports::StoreResult;

use crate::answers::Answers;
use crate::http::{self, Line};
use crate::hub::{Hub, Times};
use crate::routes::{JSON, Reply, pairs};

/// Who answers a look: the program that chose the store and what tells of the limits.
pub trait Looks: Send + Sync {
    /// What moves whenever something is stored that the limits or the logins are read from.
    /// `None` when nobody can tell now.
    fn mark(&self, now: UtcMs) -> Option<String>;

    /// The answer to a look that was asked with `asked`, as JSON.
    ///
    /// All who waited for the same news are answered together: one after the other, about
    /// one instant (`answers.now`), and with a number in `together` that is theirs and nobody
    /// else's. What a look says to everybody may be read once for them, with the mark that
    /// was read before it: what is stored meanwhile is news past that mark. Who waited and
    /// is answered by itself has a number of its own, and `None` is a command that asks about
    /// a moment of its own. `beside` is what the daemon says of itself beside the look.
    fn answer(
        &self,
        answers: &Answers<'_>,
        asked: &[(String, String)],
        together: Option<u64>,
        beside: &Beside,
    ) -> StoreResult<String>;
}

/// What the daemon keeps that a look hands on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Beside {
    /// The file that paused sessions wait on, while it is kept as it should be
    /// ([`pacer_api::About::room_file`]).
    pub room_file: Option<String>,
}

/// The moment that who asks means, in milliseconds: its own clock's, which is this
/// computer's. Taken when it is as near to the time here as two readings of one clock are.
const NOW: &str = "now";
/// The mark that who asks saw last, and for how many milliseconds it waits for another.
const SINCE: &str = "since";
const FOR: &str = "for";

/// As far apart as the moment that somebody asks about and the time here can be.
const NEAR_MS: i64 = 2_000;

/// So many wait at once at the most. One more is answered at once, as if its time were up.
/// Each keeps a connection open: fewer where the daemon may not have that many open
/// ([`may_wait`]).
const MOST_WAITING: usize = 512;

/// What a daemon has open besides those who wait: 64 connections at each of its three doors
/// (`server.rs`), and its store, logs, locks and what it watches.
const BESIDES: u64 = 256;

/// So many files that a daemon asks the system to let it have open: all who may wait, and
/// what it has open besides, twice.
pub const OPEN_FILES: u64 = 2 * (MOST_WAITING as u64 + BESIDES);

/// How many may wait where the daemon may have `open` files at once: a service on a Mac
/// may have 256 unless it asks for more, and there 512 that waited took every file it could
/// open. `None` where nobody says.
pub fn may_wait(open: Option<u64>) -> usize {
    let most = open.map_or(MOST_WAITING as u64, |open| open.saturating_sub(BESIDES));
    usize::try_from(most).map_or(MOST_WAITING, |most| most.min(MOST_WAITING))
}

/// The longest that one waits, whatever it asks for: it comes again.
pub const LONGEST_WAIT_MS: i64 = 5 * 60 * 1000;

/// How often the one thread looks whether somebody else stored something, and whether a clock
/// that stood still, as while the computer slept, is past the time of some of them.
const GLANCE: Duration = Duration::from_secs(2);

/// For an answer to be taken. It is a few thousand bytes, which the system takes at once
/// unless whoever asked has stopped.
const TO_WRITE: Duration = Duration::from_secs(1);

/// The name of the one thread that has all who wait for news, and answers them.
pub const LOOKS: &str = "looks";

/// Those that wait for news, whether their thread runs, and how many may.
pub(crate) struct Lobby(Mutex<Waiting>, AtomicUsize);

impl Default for Lobby {
    fn default() -> Self {
        Self(Mutex::default(), AtomicUsize::new(MOST_WAITING))
    }
}

#[derive(Default)]
struct Waiting {
    all: Vec<One>,
    is_kept: bool,
    /// How often some of them were answered together, or one by itself.
    answered: u64,
}

impl Waiting {
    /// The number of those who are answered together next.
    fn next(&mut self) -> u64 {
        self.answered += 1;
        self.answered
    }
}

struct One {
    line: Box<dyn Line>,
    asked: Vec<(String, String)>,
    /// The mark that it saw.
    since: String,
    /// When it came, and when its time is up, by the clock on the wall.
    came: UtcMs,
    until: UtcMs,
}

impl One {
    /// Its time is up, or the clock was set back past when it came, after which its time
    /// would be up later by as much: it is answered with what there is, and asks again.
    fn is_due(&self, now: UtcMs) -> bool {
        self.until <= now || now < self.came
    }
}

impl Lobby {
    fn waiting(&self) -> MutexGuard<'_, Waiting> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// As [`may_wait`] says.
    pub(crate) fn hold_at_most(&self, most: usize) {
        self.1.store(most.min(MOST_WAITING), Ordering::Relaxed);
    }

    fn most(&self) -> usize {
        self.1.load(Ordering::Relaxed)
    }
}

fn given<'a>(asked: &'a [(String, String)], name: &str) -> Option<&'a str> {
    let found = asked.iter().rev().find(|(known, _)| known == name);
    found.map(|(_, value)| value.as_str())
}

/// Answers `/v1/look`, now or once there is news.
pub(crate) fn answer(line: &mut dyn Line, hub: &Hub, query: &str) -> io::Result<()> {
    let Some(looks) = hub.looks() else {
        return http::write(line, &Reply::text(404, "Not Found\n"));
    };
    let asked = pairs(query);
    let time = given(&asked, FOR).and_then(|time| time.parse::<i64>().ok());
    let wait = given(&asked, SINCE).zip(time.filter(|time| *time > 0));
    if let Some((since, time)) = wait {
        let now = hub.clock().now();
        // Looked at before it is kept, so that what comes from now on is news to it.
        let is_same = hub.in_its_turn(|| looks.mark(now)).as_deref() == Some(since);
        if let Some(kept) = is_same.then(|| line.keep()).flatten() {
            let one = One {
                line: kept,
                since: since.to_owned(),
                came: now,
                until: UtcMs(now.0.saturating_add(time.min(LONGEST_WAIT_MS))),
                asked,
            };
            return match keep(hub, one) {
                Ok(()) => Ok(()),
                Err(one) => http::write(line, &hub.look_at_once(looks, &one.asked)),
            };
        }
        return http::write(line, &hub.look_at_once(looks, &asked));
    }
    http::write(line, &hub.look(looks, &asked))
}

/// Has `one` wait, unless too many do or nothing can keep them.
fn keep(hub: &Hub, one: One) -> Result<(), One> {
    let lobby = hub.lobby();
    let mut waiting = lobby.waiting();
    if waiting.all.len() >= lobby.most() || hub.bell.is_stopping() {
        return Err(one);
    }
    // The thread sleeps until the first time that is up, or the next glance. Only a time that
    // is up before all of them needs it to wake, and look at the store once more: after news
    // everybody who was told asks again at once, and each woke it.
    let first = waiting.all.iter().map(|one| one.until).min();
    let is_first = first.is_none_or(|first| one.until < first);
    if !waiting.is_kept {
        let Some(hub) = hub.shared() else {
            return Err(one);
        };
        let thread = thread::Builder::new().name(LOOKS.to_owned());
        if thread.spawn(move || keep_lobby(&hub)).is_err() {
            return Err(one);
        }
        waiting.is_kept = true;
    }
    waiting.all.push(one);
    drop(waiting);
    if is_first {
        hub.wake_lobby();
    }
    Ok(())
}

/// Answers those whose time is up or who have not seen what there is now, until nobody waits.
fn keep_lobby(hub: &Hub) {
    loop {
        // Before looking: what comes while it looks wakes it at once.
        let woken = hub.times();
        let now = hub.clock().now();
        let is_over = hub.bell.is_stopping();
        let mark = hub
            .looks()
            .and_then(|looks| hub.in_its_turn(|| looks.mark(now)));
        let (due, next, together) = {
            let mut waiting = hub.lobby().waiting();
            // Who went away needs no answer, and keeps no file open for it.
            waiting.all.retain_mut(|one| !one.line.is_gone());
            let is_due = |one: &One| {
                is_over || one.is_due(now) || mark.as_deref() != Some(one.since.as_str())
            };
            let (due, stay): (Vec<_>, Vec<_>) = waiting.all.drain(..).partition(is_due);
            waiting.all = stay;
            let next = waiting.all.iter().map(|one| one.until).min();
            // Under the lock: whoever comes now starts another thread.
            if waiting.all.is_empty() && due.is_empty() {
                waiting.is_kept = false;
                return;
            }
            (due, next, waiting.next())
        };
        // About a moment after the mark was read, never before: the mark counts every reading
        // stored, whatever its time, so news stored between the clock read above and the mark
        // would otherwise be answered about a moment before it came, and a look of that moment
        // need not see it. With the clock set back meanwhile, it is `now`, as it was.
        let at = hub.clock().now().max(now);
        for mut one in due {
            // At the end nobody gets an answer: they see that the connection is closed, and
            // look for themselves. Who went away meanwhile needs none.
            let looks = hub.looks().filter(|_| !is_over);
            let Some(looks) = looks else { continue };
            // All of them about the one instant at which they were found due: news of a
            // limit comes to every session at once, and what a look says of the limits is
            // then the same for each, so that who answers can work it out once.
            let reply = hub.look_at(looks, &one.asked, at, Some(together));
            let _ = one.line.patience(TO_WRITE);
            let _ = http::write(one.line.as_mut(), &reply);
        }
        if is_over {
            continue;
        }
        let left = next.map_or(GLANCE, |next| {
            let left = next.0.saturating_sub(hub.clock().now().0).max(0);
            Duration::from_millis(left.unsigned_abs()).min(GLANCE)
        });
        let is_same = |times: Times| times.news == woken.news && times.looks == woken.looks;
        hub.wait_while(left, is_same);
    }
}

impl Hub {
    /// One look, as [`Looks::answer`] says it, about the moment that was asked about.
    pub(crate) fn look(&self, looks: &dyn Looks, asked: &[(String, String)]) -> Reply {
        self.look_at(looks, asked, self.moment_of(asked), None)
    }

    /// The same for a command that runs here, which reads the store itself where this is not its
    /// turn `within` so long, as one that asks at the socket does: `None` then, and where the
    /// store could not be read.
    #[cfg(unix)]
    pub(crate) fn look_within(
        &self,
        within: Duration,
        looks: &dyn Looks,
        asked: &[(String, String)],
    ) -> Option<String> {
        let beside = Beside {
            room_file: self.room_file(),
        };
        let said = self.in_turn_within(within, self.moment_of(asked), |answers| {
            looks.answer(answers, asked, None, &beside)
        })?;
        let body = said.map_err(|error| self.not_answered(&error));
        body.ok()
    }

    /// The moment that was asked about: this one, or one that is near it.
    fn moment_of(&self, asked: &[(String, String)]) -> UtcMs {
        let here = self.clock().now();
        let theirs = given(asked, NOW).and_then(|now| now.parse::<i64>().ok());
        let theirs = theirs.filter(|now| (now - here.0).abs() <= NEAR_MS);
        theirs.map_or(here, UtcMs)
    }

    /// One look about now, for one that would wait and is not kept: it has seen something
    /// else than there is, as when news came in two parts and it asks after the second, or
    /// too many wait. Answered by itself, and as one that waited.
    fn look_at_once(&self, looks: &dyn Looks, asked: &[(String, String)]) -> Reply {
        let alone = self.lobby().waiting().next();
        self.look_at(looks, asked, self.clock().now(), Some(alone))
    }

    /// One look about `now`, with the number of those who are answered `together` with it.
    fn look_at(
        &self,
        looks: &dyn Looks,
        asked: &[(String, String)],
        now: UtcMs,
        together: Option<u64>,
    ) -> Reply {
        let beside = Beside {
            room_file: self.room_file(),
        };
        match self.in_turn_at(now, |answers| {
            looks.answer(answers, asked, together, &beside)
        }) {
            Ok(body) => Reply {
                status: 200,
                kind: JSON,
                headers: &[],
                body,
            },
            // Who asked reads the store itself then, and says what is wrong with it.
            Err(error) => self.not_answered(&error),
        }
    }
}

#[cfg(test)]
mod tests;
