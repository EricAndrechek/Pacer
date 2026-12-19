//! What the thread that takes things in waits for: that something changed, that it is
//! time, or that it is over.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use pacer_domain::UtcMs;
use pacer_ports::{Clock, PlatformError};

/// More paths than this are looked at as the folders that were watched.
const MOST: usize = 10_000;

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
    /// Which sources nobody watches for any more, and why.
    pub lost: Vec<(usize, PlatformError)>,
    /// Too much changed to say what.
    pub too_much: bool,
    /// When the first of it came.
    since: Option<UtcMs>,
}

impl Heard {
    pub fn is_empty(&self) -> bool {
        self.changed.is_empty() && self.lost.is_empty() && !self.too_much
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
        let mut heard = self.0.heard.lock().unwrap_or_else(PoisonError::into_inner);
        let was_empty = heard.is_empty();
        match change {
            Ok(_) if heard.too_much => {}
            Ok(paths) => heard.changed.extend(paths.iter().cloned()),
            Err(why) => heard.lost.push((source, why)),
        }
        if heard.changed.len() > MOST {
            heard.changed.clear();
            heard.too_much = true;
        }
        if heard.since.is_none() {
            heard.since = Some(self.0.clock.now());
        }
        if was_empty {
            self.0.rung.notify_all();
        }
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
