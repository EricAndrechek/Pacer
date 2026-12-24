//! The threads that answer: a few that stay, and as many more as are being answered at once.
//!
//! A thread made for each request cost a `clone`, an `mmap` and a `munmap` five to twenty times
//! a second, and left holes behind: an allocator keeps memory for the threads that used it (glibc
//! an arena for each of those that ran at once), so every burst of answers on new threads left
//! more of it held and nothing in use. Those that stay are used again instead. Nobody waits for
//! one: where all of them are busy, one more is made, as before, and ends once it has had
//! nothing to do for a while. So a slow answer, or a connection that says nothing for all its
//! seconds, holds up nobody, and how many there can be is still said by the places of each door
//! ([`crate::server`]).
//!
//! Once nothing has been asked for a moment, what the answers freed is given back to the system
//! ([`give_memory_back_with`]).

use std::cell::Cell;
use std::collections::VecDeque;
use std::io;
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use crate::server::GUEST;

/// Threads that wait for the next job when there is nothing to do. The store answers one question
/// at a time (`Hub::asking`), so more than this are seldom busy at once.
const STAYING: usize = 4;

/// How long one more than those waits for a job before it ends.
const LINGER: Duration = Duration::from_secs(10);

/// How long nobody has to ask anything before what was freed is given back. A burst of the app's
/// questions comes one after the other within milliseconds.
const QUIET: Duration = Duration::from_millis(250);

/// The least time between two of those: a trickle of questions, one every second or two as the
/// app asks, would otherwise give back after each of them, and each takes the pages away that
/// the next needs again.
const SPACING: Duration = Duration::from_secs(10);

pub type Job = Box<dyn FnOnce() + Send>;

/// One for the whole process, for every door: the threads that are there are used before any
/// is made.
static SHARED: Crew = Crew::new(GUEST, STAYING, LINGER, QUIET, SPACING, give_back_shared);

/// What gives memory back, from the program that chose it.
static GIVE_BACK: OnceLock<fn()> = OnceLock::new();

/// The crew that every door answers with.
pub fn shared() -> &'static Crew {
    &SHARED
}

/// Has the crew call `give_back` once nothing has been asked for a moment after something was:
/// the allocator keeps what was freed, and gives it back to the system only when it is told to
/// (`pacer_platform_native::memory`). The first one counts.
pub fn give_memory_back_with(give_back: fn()) {
    let _ = GIVE_BACK.set(give_back);
}

fn give_back_shared() {
    if let Some(give_back) = GIVE_BACK.get() {
        give_back();
    }
}

thread_local! {
    /// The crew that this thread is one of, for as long as it is.
    static MEMBER_OF: Cell<Option<&'static Crew>> = const { Cell::new(None) };
}

pub struct Crew {
    /// Of each thread, as a panic is told by it (`pacer`'s `parts.rs`).
    name: &'static str,
    staying: usize,
    linger: Duration,
    quiet: Duration,
    spacing: Duration,
    give_back: fn(),
    state: Mutex<State>,
    woken: Condvar,
}

struct State {
    /// Each for one of those that wait, and never more of them than there are.
    jobs: VecDeque<Job>,
    /// The crew's threads, and those of them that wait for a job.
    members: usize,
    waiting: usize,
    /// Jobs begun so far, and threads made, also for those that went on their own.
    begun: u64,
    made: u64,
    /// Something was done since memory was given back.
    owed: bool,
    /// When it was last given back.
    given_at: Option<Instant>,
}

impl Crew {
    const fn new(
        name: &'static str,
        staying: usize,
        linger: Duration,
        quiet: Duration,
        spacing: Duration,
        give_back: fn(),
    ) -> Self {
        Self {
            name,
            staying,
            linger,
            quiet,
            spacing,
            give_back,
            state: Mutex::new(State {
                jobs: VecDeque::new(),
                members: 0,
                waiting: 0,
                begun: 0,
                made: 0,
                owed: false,
                given_at: None,
            }),
            woken: Condvar::new(),
        }
    }

    /// Nothing is left half done under it: a job runs outside.
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Does `job` at once, on a thread that waits for one or else on one more. Where no thread
    /// can be made, the job is dropped with what it holds.
    pub fn run(&'static self, job: Job) -> io::Result<()> {
        let mut state = self.state();
        state.begun += 1;
        if state.waiting > state.jobs.len() {
            state.jobs.push_back(job);
            drop(state);
            self.woken.notify_one();
            return Ok(());
        }
        state.members += 1;
        state.made += 1;
        drop(state);
        let thread = thread::Builder::new().name(self.name.to_owned());
        let made = thread.spawn(move || self.work(job));
        if made.is_err() {
            let mut state = self.state();
            state.members -= 1;
            state.made -= 1;
        }
        made.map(drop)
    }

    fn work(&'static self, first: Job) {
        MEMBER_OF.set(Some(self));
        // A job that panics ends the thread, which is no member any more.
        let _member = Member;
        let mut job = first;
        loop {
            job();
            // It went on on its own, with the thread.
            if MEMBER_OF.get().is_none() {
                return;
            }
            match self.next() {
                Some(next) => job = next,
                None => return,
            }
        }
    }

    /// The next job, once there is one, or `None` when the thread is to end.
    fn next(&self) -> Option<Job> {
        let mut state = self.state();
        state.owed = true;
        state.waiting += 1;
        loop {
            if let Some(job) = state.jobs.pop_front() {
                state.waiting -= 1;
                return Some(job);
            }
            let begun = state.begun;
            let is_quiet = state.waiting == state.members;
            // Whether it may end once it has waited so long.
            let (wait, may_end) = match () {
                () if state.owed && is_quiet => {
                    // Not before `spacing` has passed since the last time.
                    let left = state.given_at.map_or(Duration::ZERO, |at| {
                        self.spacing.saturating_sub(at.elapsed())
                    });
                    (self.quiet.max(left), false)
                }
                () if state.members > self.staying => (self.linger, true),
                () => {
                    state = self
                        .woken
                        .wait(state)
                        .unwrap_or_else(PoisonError::into_inner);
                    continue;
                }
            };
            let woken = self.woken.wait_timeout(state, wait);
            let (now, waited) = woken.unwrap_or_else(PoisonError::into_inner);
            state = now;
            if !waited.timed_out() || state.begun != begun {
                continue;
            }
            if state.owed && state.waiting == state.members {
                state.owed = false;
                #[allow(clippy::disallowed_methods)] // how long threads wait for each other
                let now = Instant::now();
                state.given_at = Some(now);
                // Not one that waits while it does that: who comes meanwhile gets another.
                state.waiting -= 1;
                drop(state);
                (self.give_back)();
                state = self.state();
                state.waiting += 1;
            } else if may_end && state.members > self.staying {
                state.waiting -= 1;
                state.members -= 1;
                MEMBER_OF.set(None);
                return None;
            }
        }
    }

    #[cfg(test)]
    fn counts(&self) -> (usize, u64) {
        let state = self.state();
        (state.members, state.made)
    }
}

/// The job on this thread goes on for long, as a stream does: from now on the thread is not
/// the crew's, so that one more is made where it would have been needed, and it ends with the
/// job. On a thread of no crew it does nothing.
pub fn on_its_own() {
    if let Some(crew) = MEMBER_OF.take() {
        crew.state().members -= 1;
    }
}

/// Takes this thread out of its crew when it ends otherwise than by [`Crew::next`].
struct Member;

impl Drop for Member {
    fn drop(&mut self) {
        on_its_own();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
