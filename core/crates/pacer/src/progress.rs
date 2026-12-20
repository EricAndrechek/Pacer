//! What is going on, for whoever waits at a terminal. The first read of years of
//! work takes a while, and silence looks like a program that hangs.

use std::io::{self, IsTerminal, Write};
use std::sync::OnceLock;

use pacer_domain::UtcMs;
use pacer_engine::Progress;
use pacer_ports::Clock;

use crate::usage::grouped;

/// Most commands are done by then, and say nothing.
const SILENT: i64 = 700;
const EVERY: i64 = 100;

type Tell = Box<dyn Fn(&str) + Send + Sync>;

/// Who hears of it besides, whether or not there is a terminal.
static ALSO: OnceLock<Tell> = OnceLock::new();

/// Tells `tell` too from now on, as often as a terminal would see something new.
pub fn also_tell(tell: Tell) {
    let _ = ALSO.set(tell);
}

pub struct Shown<'a> {
    clock: &'a dyn Clock,
    /// When to write next. `None`: nobody is there to read it.
    next: Option<i64>,
    on_terminal: bool,
    written: bool,
}

impl<'a> Shown<'a> {
    pub fn new(clock: &'a dyn Clock) -> Self {
        let UtcMs(now) = clock.now();
        let on_terminal = io::stderr().is_terminal();
        let is_heard = on_terminal || ALSO.get().is_some();
        Self {
            clock,
            next: is_heard.then_some(now + SILENT),
            on_terminal,
            written: false,
        }
    }

    pub fn update(&mut self, progress: Progress) {
        self.say(|| text(progress));
    }

    /// Before something that always takes a while and cannot tell how far it is.
    pub fn begin(&mut self, what: &str) {
        self.next = self.next.map(|_| i64::MIN);
        self.say(|| what.to_owned());
    }

    /// Only now and then, however often it is called.
    pub fn say(&mut self, what: impl FnOnce() -> String) {
        let UtcMs(now) = self.clock.now();
        if self.next.is_none_or(|next| now < next) {
            return;
        }
        self.next = Some(now + EVERY);
        let what = what();
        if let Some(tell) = ALSO.get() {
            tell(&what);
        }
        if self.on_terminal {
            self.written = true;
            // It is gone when the answer comes, and no answer depends on it.
            let _ = write!(io::stderr(), "\r\x1b[2K{what}");
        }
    }
}

impl Drop for Shown<'_> {
    fn drop(&mut self) {
        if self.written {
            let _ = write!(io::stderr(), "\r\x1b[2K");
        }
    }
}

fn text(progress: Progress) -> String {
    match progress {
        Progress::Waiting => "Waiting for another pacer to finish reading…".to_owned(),
        Progress::CountingAnew => "Prices or projects changed, counting again…".to_owned(),
        Progress::Reading { requests, .. } => format!(
            "Reading what is new: {} requests so far…",
            grouped(requests as u64)
        ),
        Progress::Looking { folders } => format!(
            "Looking at {} folders to tell projects apart…",
            grouped(folders as u64)
        ),
    }
}
