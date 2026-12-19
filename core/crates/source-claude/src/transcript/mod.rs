//! The transcripts Claude Code writes as it works: one JSON Lines file for each
//! session and for each subagent, appended to, sometimes rewritten.
//!
//! A line becomes facts in `reader`, `answers` and `refusals`. Everything else
//! here is about reading each line once: which files there are (`places`,
//! `files`), where reading stopped (`checkpoint`), and lines of any length in
//! bounded memory (`lines`).

mod answers;
mod batches;
mod checkpoint;
mod files;
mod lines;
pub(crate) mod loose;
mod places;
mod reader;
mod refusals;
#[cfg(test)]
pub(crate) mod testing;
mod time;
mod usage;
mod wire;

use std::collections::HashSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{fs, io, thread};

use pacer_domain::{SourceId, TRANSCRIPT, WriterId};
use pacer_ports::{Batch, Checkpoint, Pass, SourceError, Stop, UsageSource, Wake};

pub use places::Places;

/// The version of this reader, which every request it makes carries. **Raise it when a
/// line gives more or other facts than before**: every transcript is then read again
/// from its start, once, and what is read replaces what an older version made of it,
/// even where that counted more. What is right does not change.
pub const READER: u32 = 2;

/// How often to look for a place to read when there is none yet.
const LOOK_AGAIN: Duration = Duration::from_secs(5 * 60);

/// Reading is mostly parsing, so it goes as fast as there are cores. Half of them,
/// and no more than this, leave the machine to the person using it.
const MOST_READERS: usize = 8;

pub struct Transcripts {
    places: Places,
    writer: WriterId,
    readers: usize,
}

impl Transcripts {
    /// `writer` is the store's id, which every fact from this machine carries.
    pub fn new(places: Places, writer: WriterId) -> Self {
        let cores = thread::available_parallelism().map_or(1, usize::from);
        Self {
            places,
            writer,
            readers: (cores / 2).clamp(1, MOST_READERS),
        }
    }

    /// How many transcripts to read at once, at most, when there are many.
    #[must_use]
    pub fn readers(mut self, most: usize) -> Self {
        self.readers = most.max(1);
        self
    }
}

fn source() -> SourceId {
    SourceId::new(TRANSCRIPT)
}

impl UsageSource for Transcripts {
    fn id(&self) -> SourceId {
        source()
    }

    fn wake(&self) -> Wake {
        let folders = self.places.projects();
        if folders.is_empty() {
            Wake::Every(LOOK_AGAIN)
        } else {
            Wake::Changes(folders)
        }
    }

    fn catch_up(
        &self,
        changed: Option<&[PathBuf]>,
        from: &[Checkpoint],
        out: &mut dyn FnMut(Batch) -> Result<(), Stop>,
    ) -> Result<Pass, SourceError> {
        // Looked for each time: the folder can appear while Pacer runs.
        let folders = self.places.projects();
        if folders.is_empty() {
            return Err(SourceError::Unavailable(
                "no folder with Claude Code transcripts",
            ));
        }
        let found = files::find(&folders, changed);
        // What was found is there, and that is nearly all of them.
        let there: HashSet<_> = found.iter().map(|file| file.path.as_os_str()).collect();
        let gone: Vec<_> = from
            .iter()
            .filter(|known| known.state.is_some())
            .filter(|known| !there.contains(OsStr::new(&known.item)))
            .filter(|known| is_gone(Path::new(&known.item)))
            .map(|known| Checkpoint {
                state: None,
                ..known.clone()
            })
            .collect();
        if !gone.is_empty() {
            out(Batch {
                checkpoints: gone,
                ..Batch::default()
            })?;
        }
        batches::read(&found, from, &self.writer, self.readers, out)
    }
}

/// Only when that is certain: a folder that may not be read just now would
/// otherwise have to be read from the start later.
fn is_gone(path: &Path) -> bool {
    matches!(fs::symlink_metadata(path), Err(error) if error.kind() == io::ErrorKind::NotFound)
}
