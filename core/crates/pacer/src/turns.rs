//! The daemon's threads that work something out from all of history take turns, and rest
//! between their pieces of work: the live estimate, the forecasts of the limits and the forecast
//! of today's spend. Each alone ran a core for as long as its work took, and they started
//! together when the first answers were asked for, beside the threads that answer: the daemon
//! took two cores for half a minute. Now one of them works at a time, for a moment, and all of
//! them rest after it for some times as long, so that together they take a part of one core,
//! however much there is to work out.
//!
//! A piece is measured by the time the thread ran on a processor, not by the clock: what it
//! waits for a disk, or for a processor on a busy computer, costs none, and counted as work
//! it made the first live estimates take a minute and a half.
//!
//! The work is the same and gives the same: only when it is done changes. Nobody waits for
//! it; an answer says what was known before until it is there.

use std::cell::{Cell, RefCell};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use pacer_platform_native::SystemClock;
use pacer_platform_native::process::{Stopwatch, thread_time};
use pacer_ports::Clock;

/// For so long one works before the others get their turn and all rest.
const PIECE: Duration = Duration::from_millis(50);
/// After a piece of work nobody works for so many times as long: a third of a core at most.
pub const RESTS: u32 = 2;

/// When the next piece of work may begin, on [`watch`]. Held by whoever works.
static FREE_AT: Mutex<Duration> = Mutex::new(Duration::ZERO);

fn watch() -> Duration {
    static WATCH: OnceLock<Stopwatch> = OnceLock::new();
    WATCH.get_or_init(Stopwatch::start).time()
}

/// For how long this thread has run on a processor: by the clock where the system does not
/// say.
fn ran() -> Duration {
    thread_time().unwrap_or_else(watch)
}

struct Turn {
    /// None where nobody rests: then nobody waits for another either.
    held: Option<MutexGuard<'static, Duration>>,
    rests: u32,
    /// What [`ran`] said when the piece began.
    since: Duration,
}

thread_local! {
    static TURN: RefCell<Option<Turn>> = const { RefCell::new(None) };
    static WORKED: Cell<Duration> = const { Cell::new(Duration::ZERO) };
}

/// For how long this thread has worked in its turns so far, without the rests between: what
/// a rest after the work goes by.
pub fn worked() -> Duration {
    let since = TURN.with(|turn| turn.borrow().as_ref().map(|turn| turn.since));
    let now = since.map(|since| ran().saturating_sub(since));
    WORKED.with(Cell::get) + now.unwrap_or_default()
}

/// Does `work` when it is this thread's turn, and has the others wait meanwhile. After each
/// piece of it the others rest for `rests` times as long as it took; with 0, as tests have it,
/// nobody rests or waits. Inside, [`breathe`] ends a piece.
///
/// The rests are of the computer's own time, whatever clock the rest of the program goes by:
/// they are for its processor.
pub fn working<T>(rests: u32, work: impl FnOnce() -> T) -> T {
    // Inside another's work it is part of that.
    if TURN.with(|turn| turn.borrow().is_some()) {
        return work();
    }
    take(rests);
    // Also where the work panics: whoever catches that goes on, and so must the others.
    struct Given;
    impl Drop for Given {
        fn drop(&mut self) {
            give();
        }
    }
    let _given = Given;
    work()
}

/// Between two pieces of work, where nothing is held that another thread waits for: once this
/// thread has worked for a moment, the others get their turn and all rest. Outside
/// [`working`], nothing.
pub fn breathe() {
    let turn = TURN.with(|turn| {
        let turn = turn.borrow();
        let turn = turn.as_ref()?;
        let is_due = turn.rests > 0 && ran().saturating_sub(turn.since) >= PIECE;
        is_due.then_some(turn.rests)
    });
    if let Some(rests) = turn {
        give();
        take(rests);
    }
}

fn take(rests: u32) {
    let held = loop {
        if rests == 0 {
            break None;
        }
        let held = FREE_AT.lock().unwrap_or_else(PoisonError::into_inner);
        let rest = held.saturating_sub(watch());
        if rest.is_zero() {
            break Some(held);
        }
        drop(held);
        SystemClock.sleep(rest);
    };
    let since = ran();
    TURN.with(|turn| {
        *turn.borrow_mut() = Some(Turn { held, rests, since });
    });
}

fn give() {
    let Some(mut turn) = TURN.with(|turn| turn.borrow_mut().take()) else {
        return;
    };
    let took = ran().saturating_sub(turn.since);
    WORKED.with(|worked| worked.set(worked.get() + took));
    if let Some(held) = turn.held.as_mut() {
        **held = watch() + took * turn.rests;
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::disallowed_methods)]

    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::thread;
    use std::time::Instant;

    use super::*;

    /// Works for so long, as the thread's own time has it.
    fn spin(time: Duration) {
        let began = ran();
        while ran().saturating_sub(began) < time {
            std::hint::spin_loop();
        }
    }

    /// Two threads with a quarter second of work each, in pieces: never both at once, and
    /// together they work a third of the time at most.
    #[test]
    fn those_who_work_take_turns_and_rest() {
        let at_work = Arc::new(AtomicU64::new(0));
        let began = Instant::now();
        let threads: Vec<_> = (0..2)
            .map(|_| {
                let at_work = Arc::clone(&at_work);
                thread::spawn(move || {
                    let before = worked();
                    working(RESTS, || {
                        for _ in 0..25 {
                            assert_eq!(at_work.fetch_add(1, Ordering::SeqCst), 0);
                            spin(Duration::from_millis(10));
                            at_work.fetch_sub(1, Ordering::SeqCst);
                            breathe();
                        }
                    });
                    worked().saturating_sub(before)
                })
            })
            .collect();
        let worked: Duration = threads.into_iter().map(|it| it.join().unwrap()).sum();
        let took = began.elapsed();
        assert!(worked >= Duration::from_millis(500), "worked {worked:?}");
        // But for the rest after the last piece, which nobody here waits for.
        let rested = (worked - PIECE * 2) * RESTS;
        assert!(took >= worked + rested, "{worked:?} of work took {took:?}");
    }

    /// With no rests, as tests of the threads have it, nobody waits, and outside of work
    /// nothing happens at all.
    #[test]
    fn without_rests_nobody_waits() {
        breathe();
        let began = Instant::now();
        let before = worked();
        working(0, || {
            spin(PIECE * 2);
            breathe();
            working(RESTS, breathe);
        });
        let ran_for = worked().saturating_sub(before);
        assert!(ran_for >= PIECE * 2 && ran_for < PIECE * 3, "{ran_for:?}");
        assert!(began.elapsed() < Duration::from_secs(60));
    }
}
