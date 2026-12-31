//! Where facts come from. A source knows one way an agent leaves a trace and
//! nothing of the store: it is told where it stopped, and hands over batches.

use std::collections::BTreeSet;
use std::fmt;
use std::ops::AddAssign;
use std::path::PathBuf;
use std::sync::Arc;

use pacer_domain::{Fact, ProviderId, SourceId, UtcMs};

use crate::{Batch, Checkpoint, Missed, failed};

/// An agent Pacer can read: what its crate exports, and the one line the program
/// adds to its list.
pub struct Provider {
    pub id: ProviderId,
    pub name: String,
    pub sources: Vec<Arc<dyn UsageSource>>,
    pub pushed: Vec<Arc<dyn PushSource>>,
}

/// Something Pacer reads: transcripts, an inbox file, a usage endpoint.
///
/// One call reads what is new and returns, so a command that opens the store,
/// catches up and exits does exactly what a daemon does each time it is woken.
pub trait UsageSource: Send + Sync {
    fn id(&self) -> SourceId;

    /// When the daemon should call [`UsageSource::catch_up`] again.
    fn wake(&self) -> Wake;

    /// What it hands over is gone once it is stored ([`Batch::only_copy`]), as files that
    /// are deleted then. A daemon takes it in without waiting for a long history of another
    /// source to be read first.
    fn is_only_copy(&self) -> bool {
        false
    }

    /// Hands everything since `from` to `out`, in batches small enough to hold in
    /// memory, each with the checkpoints that make it unnecessary to read again.
    /// `out` returns once the batch is stored; on [`Stop`] return at once.
    ///
    /// `changed` is what the watcher reported, files or folders, and `from` is then
    /// only what [`crate::Ledger::checkpoints`] gives for those, so that one new line
    /// costs the same however many files there are. `None` is a look at everything,
    /// with every checkpoint: at the start and now and then, as a watcher can miss
    /// a change.
    ///
    /// A line that cannot be read is skipped and counted, never an error.
    fn catch_up(
        &self,
        changed: Option<&[PathBuf]>,
        from: &[Checkpoint],
        out: &mut dyn FnMut(Batch) -> Result<(), Stop>,
    ) -> Result<Pass, SourceError>;
}

/// Something an agent sends to Pacer as it works: telemetry, a plugin's
/// readings, a statusline's input.
pub trait PushSource: Send + Sync {
    fn id(&self) -> SourceId;

    /// What one message says. Reads nothing else.
    fn decode(&self, message: &[u8], received: UtcMs) -> Result<Told, SourceError>;
}

/// What a message to a [`PushSource`] says. The message is gone once it is read, so whoever
/// gets this keeps all of it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Told {
    pub facts: Vec<Fact>,
    /// What it says was used and this version does not count.
    pub missed: Vec<Missed>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wake {
    /// When something under these folders changes.
    Changes(Vec<PathBuf>),
    /// There is no such folder yet. Nobody tells when there is one, so whoever waits for it
    /// asks this again every few seconds: to find out takes no time to speak of.
    NotYet,
}

/// What one look could not use. What an answer is missing, such as a line of a transcript,
/// is not in here: the source tells the store of it ([`Gaps`](crate::Gaps)), so that an
/// answer says the same whoever looked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pass {
    /// Messages that could not be read and are gone.
    pub skipped: u64,
    /// Files and folders that are there and could not be opened or read to their end.
    /// Tried again at every look.
    pub unread: u64,
    /// Files and folders that went away while they were looked at. Deleted, or only moved to
    /// where had been looked already: the next look tells. Nothing is wrong with them, so it
    /// matters only to who has to have seen everything.
    pub gone: u64,
    /// Messages in a form that only a newer Pacer knows. Kept for it for a while, and said
    /// as long as they are there.
    pub newer: u64,
    /// Names of numbers in messages about what was used that this version does not count,
    /// and of those it counts and could not read.
    pub uncounted: BTreeSet<String>,
    /// Names of fields that are new or missing. Names only, never a value.
    pub drift: BTreeSet<String>,
}

impl AddAssign for Pass {
    fn add_assign(&mut self, more: Self) {
        self.skipped += more.skipped;
        self.unread += more.unread;
        self.gone += more.gone;
        self.newer += more.newer;
        self.uncounted.extend(more.uncounted);
        self.drift.extend(more.drift);
    }
}

/// The engine wants no more: it is shutting down, or could not store the batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stop;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceError {
    /// Nothing to read here now: no such folder, no network. Try again later.
    Unavailable(&'static str),
    /// The login was refused. Trying again with the same one is pointless.
    Unauthorized,
    Stopped,
    /// Anything else. `what` was being done, and the code the system or a library
    /// gave for it.
    Failed {
        what: &'static str,
        code: Option<i32>,
    },
}

impl fmt::Display for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(why) => write!(f, "unavailable: {why}"),
            Self::Unauthorized => f.write_str("the login was refused"),
            Self::Stopped => f.write_str("stopped"),
            Self::Failed { what, code } => failed(f, what, *code),
        }
    }
}

impl std::error::Error for SourceError {}

impl From<Stop> for SourceError {
    fn from(_: Stop) -> Self {
        Self::Stopped
    }
}
