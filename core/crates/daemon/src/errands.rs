//! What takes a server to know: asked for now and then, on a thread of its own, as an answer
//! can take half a minute. Whoever asks a question here never waits for one of those.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use std::{fs, io, thread};

use pacer_domain::UtcMs;

use crate::hub::Hub;

const MINUTE: i64 = 60 * 1000;

/// From one look at whether it is time to the next. A look costs a few microseconds.
pub const GLANCE: Duration = Duration::from_secs(5);

/// Not at once after a start: the computer may have no network yet, and a daemon that is
/// started again and again must not ask again and again.
pub(crate) const SETTLED: i64 = MINUTE;

/// When nobody answered, or when what somebody misses was not there yet. A laptop can be
/// online for an hour a day.
const AGAIN: i64 = 60 * MINUTE;

/// When it may not look, until it is asked whether it may now. And from one question whether
/// something is missed to the next.
const NOT_NOW: i64 = 10 * MINUTE;

/// For the person alone, whatever the umask says.
fn write_for_owner(path: &std::path::Path, text: &[u8]) -> io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};

    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    file.write_all(text)
}

/// Looks whether it is time, and does it if so.
pub type Errand = Box<dyn FnMut(&Hub) + Send>;

/// Starts doing them, one after the other, until [`Hub::stop`].
pub fn run_errands(mut errands: Vec<Errand>, hub: &Arc<Hub>) -> io::Result<()> {
    let hub = Arc::clone(hub);
    let thread = thread::Builder::new().name("errands".to_owned());
    thread.spawn(move || {
        while !hub.bell.is_stopping() {
            errands.iter_mut().for_each(|errand| errand(&hub));
            hub.bell.pause(GLANCE);
        }
    })?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Looked {
    /// What there is to say about it, if anything.
    Answered(Option<String>),
    /// Nobody could be asked, and why.
    NoAnswer(String),
    /// Nobody was asked, as somebody turned it off.
    Off,
}

/// Something that is looked for every few hours, however often the daemon is started.
pub struct NowAndThen {
    look: Box<dyn Fn() -> Looked + Send>,
    every: i64,
    is_missed: Box<dyn Fn() -> bool + Send>,
    /// From when that is asked, where it is not due yet.
    early: UtcMs,
    /// Where it is written down when somebody answered last.
    looked: PathBuf,
    /// Not known before the first [`NowAndThen::turn`].
    due: Option<UtcMs>,
    /// The same trouble is said once, however long it lasts.
    said: Option<String>,
}

impl NowAndThen {
    pub fn new(
        every: Duration,
        looked: PathBuf,
        look: impl Fn() -> Looked + Send + 'static,
    ) -> Self {
        Self {
            look: Box::new(look),
            every: i64::try_from(every.as_millis()).unwrap_or(i64::MAX),
            is_missed: Box::new(|| false),
            early: UtcMs(0),
            looked,
            due: None,
            said: None,
        }
    }

    /// Every hour for as long as `is_missed` says that somebody waits for it.
    #[must_use]
    pub fn sooner_if(mut self, is_missed: impl Fn() -> bool + Send + 'static) -> Self {
        self.is_missed = Box::new(is_missed);
        self
    }

    fn first(&self, now: i64) -> i64 {
        let looked = fs::read_to_string(&self.looked).ok();
        let looked: Option<i64> = looked.and_then(|text| text.trim().parse().ok());
        // A time that has not come yet was written by a wrong clock.
        let looked = looked.filter(|at| (*at..at.saturating_add(self.every)).contains(&now));
        looked.map_or(now, |at| at + self.every).max(now + SETTLED)
    }

    pub fn turn(&mut self, hub: &Hub) {
        let UtcMs(now) = hub.clock().now();
        let due = self.due.map_or_else(
            || {
                let due = self.first(now);
                let looked = due.saturating_sub(self.every);
                self.early = UtcMs((looked + AGAIN).max(now + SETTLED));
                due
            },
            |due| due.0,
        );
        // A clock that was set back must not put it off for longer.
        self.due = Some(UtcMs(due.min(now.saturating_add(self.every))));
        self.early.0 = self.early.0.min(now.saturating_add(AGAIN));
        if due > now && !self.is_missed_at(now) {
            return;
        }
        let looked = (self.look)();
        let UtcMs(now) = hub.clock().now(); // a download can take a while
        let (says, wait) = match looked {
            Looked::Answered(says) => {
                // Not written down, it is only asked sooner after the next start.
                let _ = write_for_owner(&self.looked, now.to_string().as_bytes());
                (says, self.every)
            }
            Looked::NoAnswer(why) => (Some(why), AGAIN),
            Looked::Off => (None, NOT_NOW),
        };
        self.due = Some(UtcMs(now.saturating_add(wait)));
        self.early = UtcMs(now.saturating_add(wait.min(AGAIN)));
        if let Some(says) = &says
            && self.said.as_ref() != Some(says)
        {
            hub.say(says);
        }
        self.said = says;
    }

    fn is_missed_at(&mut self, now: i64) -> bool {
        if self.early.0 > now {
            return false;
        }
        self.early = UtcMs(now.saturating_add(NOT_NOW));
        (self.is_missed)()
    }
}
