//! Becoming the next version: looks for one now and then, if this program can, and ends
//! once another lies where it was started from, whoever put it there. Its service starts
//! that one.
//!
//! On a thread of its own, as a download can take minutes. The end is asked for as when the
//! system does it: what is being stored is finished first.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use std::{fs, io, thread};

use pacer_domain::UtcMs;
use pacer_update::CHECK_EVERY;

use crate::hub::Hub;

const MINUTE: i64 = 60 * 1000;

/// For this long an old daemon goes on, or until a download it is in the middle of ends. A
/// look costs a few microseconds.
pub const GLANCE: Duration = Duration::from_secs(5);

/// Not at once after a start: the computer may have no network yet, and a daemon that is
/// started again and again must not ask again and again.
const SETTLED: i64 = MINUTE;

/// When nobody answered. A laptop can be online for an hour a day.
const AGAIN: i64 = 60 * MINUTE;

/// When it may not look, until it is asked whether it may now.
const NOT_NOW: i64 = 10 * MINUTE;

pub struct Renew {
    /// Whether another program lies where this one was started from.
    pub is_replaced: Box<dyn Fn() -> bool + Send>,
    /// Looks for a newer version and puts it there. `None`: this program cannot.
    pub look: Option<Box<dyn Fn() -> Looked + Send>>,
    /// Where to write down when it looked, for after the next start.
    pub looked: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Looked {
    /// What there is to say about it, if anything.
    Answered(Option<String>),
    /// Nobody could be asked, and why.
    NoAnswer(String),
    /// Nobody was asked, as it does not update by itself.
    Off,
}

/// Starts doing so, until [`Hub::stop`], which is also what this calls in the end.
pub fn renew(with: Renew, hub: &Arc<Hub>) -> io::Result<()> {
    let hub = Arc::clone(hub);
    let thread = thread::Builder::new().name("renew".to_owned());
    thread.spawn(move || {
        let mut renewing = Renewing::new(with, hub);
        while renewing.goes_on() {
            renewing.hub.bell.pause(GLANCE);
        }
    })?;
    Ok(())
}

struct Renewing {
    with: Renew,
    hub: Arc<Hub>,
    due: UtcMs,
    /// The same trouble is said once, however long it lasts.
    said: Option<String>,
}

fn every() -> i64 {
    i64::try_from(CHECK_EVERY.as_millis()).unwrap_or(i64::MAX)
}

impl Renewing {
    fn new(with: Renew, hub: Arc<Hub>) -> Self {
        let UtcMs(now) = hub.clock().now();
        let looked = fs::read_to_string(&with.looked).ok();
        let looked: Option<i64> = looked.and_then(|text| text.trim().parse().ok());
        // A time that has not come yet was written by a wrong clock.
        let looked = looked.filter(|at| (*at..at.saturating_add(every())).contains(&now));
        let due = looked.map_or(now, |at| at + every()).max(now + SETTLED);
        Self {
            with,
            hub,
            due: UtcMs(due),
            said: None,
        }
    }

    /// One look at whether it is over and whether it is time.
    fn goes_on(&mut self) -> bool {
        if self.hub.bell.is_stopping() {
            return false;
        }
        if (self.with.is_replaced)() {
            self.hub.say(
                "Another version of Pacer was put in the place of this one, which ends now. A \
                 service starts the new one; without a service, start it yourself.",
            );
            self.hub.stop();
            return false;
        }
        let UtcMs(now) = self.hub.clock().now();
        // A clock that was set back must not put it off for longer.
        self.due = self.due.min(UtcMs(now.saturating_add(every())));
        if self.due.0 <= now {
            self.look();
        }
        true
    }

    fn look(&mut self) {
        let Some(look) = &self.with.look else {
            self.due = UtcMs(i64::MAX);
            return;
        };
        let looked = look();
        let UtcMs(now) = self.hub.clock().now(); // a download can take a while
        let (says, wait) = match looked {
            Looked::Answered(says) => {
                // Not written down, it is only asked sooner after the next start.
                let _ = fs::write(&self.with.looked, now.to_string());
                (says, every())
            }
            Looked::NoAnswer(why) => (Some(why), AGAIN),
            Looked::Off => (None, NOT_NOW),
        };
        self.due = UtcMs(now + wait);
        if let Some(says) = &says
            && self.said.as_ref() != Some(says)
        {
            self.hub.say(says);
        }
        self.said = says;
    }
}

#[cfg(test)]
mod tests;
