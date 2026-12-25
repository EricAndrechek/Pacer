//! What the thread that takes things in waits for: that something changed, that it is
//! time, or that it is over.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use pacer_domain::{Fact, SourceId, UtcMs};
use pacer_engine::Engine;
use pacer_ports::{Clock, Missed, PlatformError};

use crate::hub::Hub;

/// More paths than this are looked at as the folders that were watched.
const MOST: usize = 10_000;

/// Of what agents send by themselves, what waits to be stored. A busy hour has a few hundred.
pub const MOST_PUSHED: usize = 4096;

#[derive(Clone)]
pub struct Bell(Arc<Inner>);

struct Inner {
    clock: Arc<dyn Clock>,
    heard: Mutex<Heard>,
    rung: Condvar,
    stopping: AtomicBool,
    /// It is over, or somebody waits for something that only takes a moment.
    pausing: AtomicBool,
}

/// What only the thread that writes can do, which takes a moment and somebody waits for.
pub type Wanted = Box<dyn FnOnce(&Engine, &Hub) + Send>;

#[derive(Default)]
pub struct Heard {
    pub changed: BTreeSet<PathBuf>,
    /// What agents sent by themselves.
    pub pushed: Vec<Fact>,
    /// What nobody understood of that.
    pub missed: Vec<(SourceId, Missed)>,
    /// Which sources nobody watches for any more, and why.
    pub lost: Vec<(usize, PlatformError)>,
    /// Too much changed to say what.
    pub too_much: bool,
    /// Of what changed, some is the only copy of what it says
    /// ([`is_only_copy`](pacer_ports::UsageSource::is_only_copy)).
    only_copy: bool,
    /// What was taken before could not be stored yet.
    pub again: bool,
    /// When the first of it came.
    since: Option<UtcMs>,
    /// How often something was taken, and up to which time all of that is in the store.
    taken: u64,
    stored: u64,
    /// Somebody waits for what was heard.
    hurry: bool,
    /// Not among what is taken in: it comes before.
    wanted: Vec<Wanted>,
}

impl Heard {
    pub fn is_empty(&self) -> bool {
        let is_silent = self.pushed.is_empty() && self.missed.is_empty();
        is_silent
            && self.changed.is_empty()
            && self.lost.is_empty()
            && !self.too_much
            && !self.again
    }
}

impl Bell {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self(Arc::new(Inner {
            clock,
            heard: Mutex::default(),
            rung: Condvar::new(),
            stopping: AtomicBool::new(false),
            pausing: AtomicBool::new(false),
        }))
    }

    pub fn stopping(&self) -> &AtomicBool {
        &self.0.stopping
    }

    /// For whoever takes in and asks often, such as a source between two batches: a long
    /// history goes on later from where it was.
    pub fn pausing(&self) -> &AtomicBool {
        &self.0.pausing
    }

    pub fn is_pausing(&self) -> bool {
        self.0.pausing.load(Ordering::Relaxed)
    }

    pub fn is_stopping(&self) -> bool {
        self.0.stopping.load(Ordering::Relaxed)
    }

    /// Ends [`crate::follow`] as soon as it can.
    pub fn stop(&self) {
        // Under the lock, or whoever is about to wait would miss it.
        let mut heard = self.0.heard.lock().unwrap_or_else(PoisonError::into_inner);
        self.0.stopping.store(true, Ordering::Relaxed);
        self.0.pausing.store(true, Ordering::Relaxed);
        heard.wanted.clear(); // which tells whoever waits
        self.0.rung.notify_all();
        drop(heard);
    }

    /// Has something done. It is dropped when it is over.
    pub fn want(&self, wanted: Wanted) {
        let mut heard = self.0.heard.lock().unwrap_or_else(PoisonError::into_inner);
        if !self.is_stopping() {
            heard.wanted.push(wanted);
            self.0.pausing.store(true, Ordering::Relaxed);
            self.0.rung.notify_all();
        }
    }

    /// All that somebody wants to have done, the first one first.
    pub fn take_wanted(&self) -> Vec<Wanted> {
        let mut heard = self.0.heard.lock().unwrap_or_else(PoisonError::into_inner);
        self.0.pausing.store(self.is_stopping(), Ordering::Relaxed);
        std::mem::take(&mut heard.wanted)
    }

    /// `source` is whose roots the paths are under.
    pub fn ring(&self, source: usize, only_copy: bool, change: Result<&[PathBuf], PlatformError>) {
        self.hear(|heard| {
            heard.only_copy |= only_copy && change.is_ok();
            match change {
                Ok(_) if heard.too_much => {}
                Ok(paths) => heard.changed.extend(paths.iter().cloned()),
                Err(why) => heard.lost.push((source, why)),
            }
            if heard.changed.len() > MOST {
                heard.changed.clear();
                heard.too_much = true;
            }
        });
    }

    /// Something to store as it is. `false` when too much of that waits already.
    pub fn push(&self, facts: Vec<Fact>) -> bool {
        // A reading of a limit, and whose login is where, is stored at once, as if somebody
        // waited for it: the gate reads the store and what waits in the inbox, and does not
        // hurry the daemon. They come once a minute or so for each login.
        let is_urgent = facts
            .iter()
            .any(|fact| matches!(fact, Fact::Limit(_) | Fact::Account(_)));
        let has_room = self.hear(|heard| {
            let has_room = heard.pushed.len() + facts.len() <= MOST_PUSHED;
            if has_room {
                heard.pushed.extend(facts);
                heard.hurry |= is_urgent;
            }
            has_room
        });
        if has_room && is_urgent {
            // Who gathers more of what was heard before stops for this.
            self.0.rung.notify_all();
        }
        has_room
    }

    /// What somebody sent and nobody understood. Never too much: of what is in no answer
    /// some is enough.
    pub fn miss(&self, missed: Vec<(SourceId, Missed)>) {
        self.hear(|heard| {
            heard.missed.extend(missed);
            heard.missed.truncate(MOST_PUSHED);
        });
    }

    /// What was taken waits still, with whoever took it.
    pub fn again(&self) {
        self.hear(|heard| heard.again = true);
    }

    /// As if too much had changed to say what.
    pub fn look_again(&self) {
        self.hear(|heard| heard.too_much = true);
    }

    fn hear<T>(&self, hear: impl FnOnce(&mut Heard) -> T) -> T {
        let mut heard = self.0.heard.lock().unwrap_or_else(PoisonError::into_inner);
        let was_empty = heard.is_empty();
        let answer = hear(&mut heard);
        if heard.since.is_none() && !heard.is_empty() {
            heard.since = Some(self.0.clock.now());
        }
        if was_empty {
            self.0.rung.notify_all();
        }
        answer
    }

    /// Waits until something is heard, for at most `most`.
    pub fn wait(&self, most: Duration) {
        let heard = self.0.heard.lock().unwrap_or_else(PoisonError::into_inner);
        let nothing = |heard: &mut Heard| heard.is_empty() && !self.is_pausing();
        let _ = self.0.rung.wait_timeout_while(heard, most, nothing);
    }

    /// Waits that long, whatever is heard, unless it is over.
    pub fn pause(&self, time: Duration) {
        let heard = self.0.heard.lock().unwrap_or_else(PoisonError::into_inner);
        let going_on = |_: &mut Heard| !self.is_stopping();
        let _ = self.0.rung.wait_timeout_while(heard, time, going_on);
    }

    /// The same for more to come with what was heard, unless somebody is waiting for that.
    pub fn gather(&self, time: Duration) {
        let heard = self.0.heard.lock().unwrap_or_else(PoisonError::into_inner);
        let going_on = |heard: &mut Heard| !heard.hurry && !self.is_pausing();
        let _ = self.0.rung.wait_timeout_while(heard, time, going_on);
    }

    /// Waits until all that was heard until now is in the store, for at most `most`, and
    /// says whether it is. Nothing to wait for takes no time.
    pub fn hurry(&self, most: Duration) -> bool {
        let mut heard = self.0.heard.lock().unwrap_or_else(PoisonError::into_inner);
        let wanted = heard.taken + u64::from(!heard.is_empty());
        if heard.stored >= wanted {
            return true;
        }
        heard.hurry = true;
        self.0.rung.notify_all();
        let waiting = |heard: &mut Heard| heard.stored < wanted && !self.is_stopping();
        let waited = self.0.rung.wait_timeout_while(heard, most, waiting);
        let (heard, _) = waited.unwrap_or_else(PoisonError::into_inner);
        heard.stored >= wanted
    }

    /// All that was heard. What comes from now on is for the next time, but what was
    /// taken still counts as waiting until [`Bell::done`].
    pub fn take(&self) -> Heard {
        let mut heard = self.0.heard.lock().unwrap_or_else(PoisonError::into_inner);
        let left = Heard {
            since: heard.since,
            taken: heard.taken + 1,
            stored: heard.stored,
            wanted: std::mem::take(&mut heard.wanted),
            ..Heard::default()
        };
        std::mem::replace(&mut heard, left)
    }

    /// What was taken is in the store.
    pub fn done(&self) {
        let mut heard = self.0.heard.lock().unwrap_or_else(PoisonError::into_inner);
        heard.since = match heard.is_empty() {
            true => None,
            false => Some(self.0.clock.now()),
        };
        heard.stored = heard.taken;
        self.0.rung.notify_all();
    }

    /// Whether what was heard should not wait for a long history to be read: it is the only
    /// copy of what it says, or somebody waits for it.
    pub fn may_not_wait(&self) -> bool {
        let heard = self.0.heard.lock().unwrap_or_else(PoisonError::into_inner);
        let is_sent = !heard.pushed.is_empty() || !heard.missed.is_empty();
        is_sent || heard.only_copy || heard.hurry
    }

    /// Since when something that changed is not in the store.
    pub fn waiting_since(&self) -> Option<UtcMs> {
        let heard = self.0.heard.lock();
        heard.unwrap_or_else(PoisonError::into_inner).since
    }
}

#[cfg(test)]
mod tests {
    use std::thread;
    use std::time::Instant;

    use pacer_ports::testing::ManualClock;

    use super::*;

    const LONG: Duration = Duration::from_secs(60);

    fn bell() -> Bell {
        Bell::new(Arc::new(ManualClock::at(UtcMs(0))))
    }

    fn ring(bell: &Bell) {
        bell.ring(0, false, Ok(&["/a".into()]));
    }

    #[test]
    #[allow(clippy::disallowed_methods)] // how long threads wait for each other
    fn a_hurry_ends_the_gathering_and_lasts_until_all_is_stored() {
        let bell = bell();
        let start = Instant::now();
        assert!(bell.hurry(LONG), "nothing was heard");
        ring(&bell);
        assert!(!bell.hurry(Duration::ZERO));
        thread::scope(|scope| {
            let asking = scope.spawn(|| bell.hurry(LONG));
            bell.gather(LONG);
            assert_eq!(bell.take().changed.len(), 1);
            bell.done();
            assert!(asking.join().unwrap());
        });
        assert!(bell.hurry(LONG), "it is stored");

        // What was taken could not be stored, and more came.
        ring(&bell);
        bell.take();
        assert!(!bell.hurry(Duration::ZERO));
        ring(&bell);
        bell.done();
        assert!(!bell.hurry(Duration::ZERO), "of what came last");
        bell.take();
        bell.done();
        assert!(bell.hurry(LONG));
        assert!(start.elapsed() < LONG);
    }

    /// What the server says of the limits is stored at once, as nobody hurries for it: the
    /// gate reads only the store and the inbox. The rest of what agents send waits for more.
    #[test]
    #[allow(clippy::disallowed_methods)] // how long threads wait for each other
    fn a_reading_of_a_limit_ends_the_gathering() {
        let bell = bell();
        let start = Instant::now();
        ring(&bell);
        thread::scope(|scope| {
            let gathering = scope.spawn(|| bell.gather(LONG));
            assert!(bell.push(vec![crate::testing::reading("acme", 0, 40, 1)]));
            gathering.join().unwrap();
        });
        assert!(start.elapsed() < LONG);
        assert_eq!(bell.take().pushed.len(), 1);
        bell.done();

        // So does one of whose login is where (a switch of claude-swap).
        let start = Instant::now();
        ring(&bell);
        thread::scope(|scope| {
            let gathering = scope.spawn(|| bell.gather(LONG));
            assert!(bell.push(vec![crate::testing::link("s1", "acme", 0)]));
            gathering.join().unwrap();
        });
        assert!(start.elapsed() < LONG);
        assert_eq!(bell.take().pushed.len(), 1);
        bell.done();

        let writer = pacer_domain::WriterId::new("w1");
        let request = crate::testing::request(&writer, "r1", 0, None);
        assert!(bell.push(vec![request.into()]));
        let gathering = Duration::from_millis(100);
        let start = Instant::now();
        bell.gather(gathering);
        assert!(start.elapsed() >= gathering);
    }

    #[test]
    fn nobody_waits_for_one_that_ends() {
        let bell = bell();
        ring(&bell);
        bell.stop();
        assert!(!bell.hurry(LONG));
    }
}
