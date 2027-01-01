//! The transcripts Claude Code writes as it works: one JSON Lines file for each
//! session and for each subagent, appended to, sometimes rewritten.
//!
//! A line becomes facts in `reader`, `answers` and `refusals`. Everything else
//! here is about reading each line once: which files there are (`places`,
//! `files`), where reading stopped (`checkpoint`), and lines of any length in
//! bounded memory (`lines`). What became no fact is counted in `gaps`. Claude
//! Desktop's sessions are in the same form, and `desktop` knows where and whose.

mod answers;
mod batches;
mod checkpoint;
mod cost_state;
mod desktop;
mod files;
mod gaps;
mod lines;
pub(crate) mod loose;
mod places;
mod reader;
mod refusals;
#[cfg(test)]
pub(crate) mod testing;
pub(crate) mod time;
mod usage;
mod used;
mod wire;

use std::collections::HashSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::{fs, io, thread};

use pacer_domain::{SourceId, TRANSCRIPT, WriterId};
use pacer_ports::{Batch, Checkpoint, Pass, SourceError, Stop, UsageSource, Wake};

pub(crate) use answers::NO_MODEL;
pub use answers::helper_marks;
use batches::Readers;
pub use desktop::has_sessions as is_of_desktop;
use desktop::{Desktop, Records};
use places::Root;
pub use places::{NO_FOLDER, Places};
pub(crate) use refusals::kind_of_status;
pub(crate) use usage::plain;

/// The version of this reader, which every request it makes carries. **Raise it when a
/// line gives more or other facts than before**: every transcript is then read again
/// from its start, once, and what is read replaces what an older version made of it,
/// even where that counted more. What is right does not change.
pub const READER: u32 = 3;
pub use used::{ClientVersion, Used};

/// Reading is mostly parsing, so it goes as fast as there are cores. Half of them,
/// and no more than this, leave the machine to the person using it.
const MOST_READERS: usize = 8;

pub struct Transcripts {
    places: Places,
    named: Named,
    writer: WriterId,
    readers: Readers,
}

/// What somebody says at the moment of where other Claude Desktops are.
type Named = Box<dyn Fn() -> Vec<PathBuf> + Send + Sync>;

impl Transcripts {
    /// `writer` is the store's id, which every fact from this machine carries.
    pub fn new(places: Places, writer: WriterId) -> Self {
        let cores = thread::available_parallelism().map_or(1, usize::from);
        Self {
            places,
            named: Box::new(Vec::new),
            writer,
            readers: Readers {
                most: (cores / 2).clamp(1, MOST_READERS),
                from: Readers::A_LONG_HISTORY,
            },
        }
    }

    /// Reads the Claude Desktops in these folders too. Asked before each look: somebody can
    /// name another one while Pacer runs.
    #[must_use]
    pub fn and_desktops(
        mut self,
        named: impl Fn() -> Vec<PathBuf> + Send + Sync + 'static,
    ) -> Self {
        self.named = Box::new(named);
        self
    }

    fn desktop(&self) -> Desktop {
        let mut places = self.places.clone();
        places.desktops.extend((self.named)());
        Desktop::find(&places)
    }

    /// How many transcripts there are, with how many bytes: what Claude Code takes on the disk for
    /// what Pacer reads. Looks at every one, and reads none.
    pub fn on_disk(&self) -> (u64, u64) {
        let projects = self.places.projects();
        let (linked, _) = places::linked(&projects);
        let roots = self.desktop().roots().0.into_iter();
        let roots = roots.chain(projects.into_iter().map(Root::of_projects));
        let found = files::find(&roots.chain(linked).collect::<Vec<_>>(), None).transcripts;
        let bytes = found.iter().map(|file| file.stamp.size).sum();
        (found.len() as u64, bytes)
    }

    /// How many transcripts to read at once, at most, when there are many: also when there is
    /// little to read in them.
    #[must_use]
    pub fn readers(mut self, most: usize) -> Self {
        self.readers = Readers {
            most: most.max(1),
            from: 0,
        };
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
        let mut folders = self.places.projects();
        let (linked, _) = places::linked(&folders);
        folders.extend(linked.into_iter().map(|root| root.folder));
        // Not one for each of their sessions: a new one would be other folders to watch.
        folders.extend(self.desktop().agents());
        if folders.is_empty() {
            return Wake::NotYet;
        }
        Wake::Changes(folders)
    }

    fn catch_up(
        &self,
        changed: Option<&[PathBuf]>,
        from: &[Checkpoint],
        out: &mut dyn FnMut(Batch) -> Result<(), Stop>,
    ) -> Result<Pass, SourceError> {
        // Looked for each time: the folder can appear while Pacer runs.
        let projects = self.places.projects();
        let desktop = self.desktop();
        let agents = desktop.agents();
        if projects.is_empty() && agents.is_empty() {
            return Err(SourceError::Unavailable(self.places.why_none()));
        }
        // A link that is new stands for what it leads to.
        let is_link = |path: &Path| {
            projects.iter().any(|all| path.parent() == Some(all)) && path.is_symlink()
        };
        let changed: Option<Vec<_>> = changed.map(|changed| {
            let followed = changed.iter().map(|path| match is_link(path) {
                true => fs::canonicalize(path).unwrap_or_else(|_| path.clone()),
                false => path.clone(),
            });
            followed.collect()
        });
        // Finding the links takes longer than reading one new line, which is hardly ever
        // in a project that is kept elsewhere.
        let in_place = |path: &PathBuf| {
            let mut places = projects.iter().chain(&agents);
            places.any(|all| path.starts_with(all))
        };
        let (linked, unread) = match &changed {
            Some(changed) if changed.iter().all(in_place) => (vec![], 0),
            _ => places::linked(&projects),
        };
        // Nor are Desktop's agents asked after for a line in somebody's own project.
        let is_of_agents = |path: &PathBuf| {
            let mut agents = agents.iter();
            agents.any(|all| path.starts_with(all) || all.starts_with(path))
        };
        let (of_agents, unread_there) = match &changed {
            Some(changed) if !changed.iter().any(is_of_agents) => (vec![], 0),
            _ => desktop.roots(),
        };
        // First, as they know whose they are, should one be named as Claude Code's folder too.
        let roots = of_agents.into_iter();
        let roots = roots.chain(projects.into_iter().map(Root::of_projects));
        let roots: Vec<_> = roots.chain(linked).collect();
        let found = files::find(&roots, changed.as_deref());
        let closed = changed.is_none().then(|| self.places.closed());
        let mut pass = Pass {
            unread: unread + unread_there + found.unread + closed.unwrap_or(0),
            gone: found.gone,
            ..Pass::default()
        };
        let found = found.transcripts;
        // What was found is there, and that is nearly all of them.
        let there: HashSet<_> = found.iter().map(|file| file.path.as_os_str()).collect();
        let gone = from
            .iter()
            .filter(|known| !there.contains(OsStr::new(&known.item)))
            .filter(|known| is_gone(Path::new(&known.item)));
        let mut last = Batch::default();
        for known in gone {
            let state = known.state.as_deref();
            let saved = state.and_then(checkpoint::Saved::of_any);
            last.gaps
                .extend(saved.map(|saved| saved.so_far.gaps.of_gone(&known.item)));
            last.checkpoints.push(Checkpoint {
                state: None,
                ..known.clone()
            });
        }
        if !last.checkpoints.is_empty() {
            out(last)?;
        }
        let with = batches::With {
            writer: &self.writer,
            records: &Records::of(desktop),
        };
        pass += batches::read(&found, from, with, self.readers, out)?;
        Ok(pass)
    }
}

/// Only when that is certain: a folder that may not be read just now would
/// otherwise have to be read from the start later.
fn is_gone(path: &Path) -> bool {
    matches!(fs::symlink_metadata(path), Err(error) if error.kind() == io::ErrorKind::NotFound)
}
