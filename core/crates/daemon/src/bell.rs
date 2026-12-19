//! What the thread that takes things in waits for: that something changed, that it is
//! time, or that it is over.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use pacer_domain::{Fact, UtcMs};
use pacer_ports::{Clock, PlatformError};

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
}

#[derive(Default)]
pub struct Heard {
    pub changed: BTreeSet<PathBuf>,
    /// What agents sent by themselves.
    pub pushed: Vec<Fact>,
    /// Which sources nobody watches for any more, and why.
    pub lost: Vec<(usize, PlatformError)>,
    /// Too much changed to say what.
    pub too_much: bool,
    /// When the first of it came.
    since: Option<UtcMs>,
}

impl Heard {
    pub fn is_empty(&self) -> bool {
        self.changed.is_empty() && self.pushed.is_empty() && self.lost.is_empty() && !self.too_much
    }
}

impl Bell {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self(Arc::new(Inner {
            clock,
            heard: Mutex::default(),
            rung: Condvar::new(),
            stopping: AtomicBool::new(false),
        }))
    }

    /// For whoever asks often, such as a source between two batches.
    pub fn stopping(&self) -> &AtomicBool {
        &self.0.stopping
    }

    pub fn is_stopping(&self) -> bool {
        self.0.stopping.load(Ordering::Relaxed)
    }

    /// Ends [`crate::follow`] as soon as it can.
    pub fn stop(&self) {
        // Under the lock, or whoever is about to wait would miss it.
        let heard = self.0.heard.lock();
        self.0.stopping.store(true, Ordering::Relaxed);
        self.0.rung.notify_all();
        drop(heard);
    }

    /// `source` is whose roots the paths are under.
    pub fn ring(&self, source: usize, change: Result<&[PathBuf], PlatformError>) {
        self.hear(|heard| {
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
        self.hear(|heard| {
            let has_room = heard.pushed.len() + facts.len() <= MOST_PUSHED;
            if has_room {
                heard.pushed.extend(facts);
            }
            has_room
        })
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
        let nothing = |heard: &mut Heard| heard.is_empty() && !self.is_stopping();
        let _ = self.0.rung.wait_timeout_while(heard, most, nothing);
    }

    /// Waits that long, whatever is heard, unless it is over.
    pub fn pause(&self, time: Duration) {
        let heard = self.0.heard.lock().unwrap_or_else(PoisonError::into_inner);
        let going_on = |_: &mut Heard| !self.is_stopping();
        let _ = self.0.rung.wait_timeout_while(heard, time, going_on);
    }

    /// All that was heard. What comes from now on is for the next time, but what was
    /// taken still counts as waiting until [`Bell::done`].
    pub fn take(&self) -> Heard {
        let mut heard = self.0.heard.lock().unwrap_or_else(PoisonError::into_inner);
        let since = heard.since;
        std::mem::replace(
            &mut heard,
            Heard {
                since,
                ..Heard::default()
            },
        )
    }

    /// What was taken is in the store.
    pub fn done(&self) {
        let mut heard = self.0.heard.lock().unwrap_or_else(PoisonError::into_inner);
        heard.since = match heard.is_empty() {
            true => None,
            false => Some(self.0.clock.now()),
        };
    }

    /// Since when something that changed is not in the store.
    pub fn waiting_since(&self) -> Option<UtcMs> {
        let heard = self.0.heard.lock();
        heard.unwrap_or_else(PoisonError::into_inner).since
    }
}
