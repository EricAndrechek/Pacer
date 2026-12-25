//! Looking at folders while they exist, and not more often than it helps.
//!
//! A folder is looked at when a request first names it, then once a day for as
//! long as it is there, because its repository can get another address, and whenever
//! a session begins in it, because another repository can be there by then. One that
//! is gone is looked at again only when a request names it again: thousands of
//! them are worktrees that will never come back.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError, mpsc};
use std::thread;
use std::time::Duration;

use pacer_domain::{FolderObservation, FolderState, ProviderId, SourceId, UtcMs};
use pacer_ports::{Batch, Checkpoint, Ledger, StoreResult};

use crate::catch_up::{Engine, Named, News, Progress};

const HOUR: i64 = 60 * 60 * 1000;
/// While a folder is there.
const LOOK_AGAIN: i64 = 24 * HOUR;
/// After a look that found nothing out, such as at a disk that is not connected.
const TRY_AGAIN: i64 = HOUR;
/// A folder that is gone and is still named: by a session whose worktree was removed
/// under it, with every request.
const GONE_AGAIN: i64 = 10 * 60 * 1000;

/// Looks stored at once.
const BATCH: usize = 500;

/// Half the cores and no more than this, as for reading transcripts. A look waits
/// for the disk, and sometimes for git.
const MOST_LOOKERS: usize = 8;

/// The item under which the store keeps when the next look is due, so that a
/// command with nothing new does not go through every folder to find out. All the
/// others are folders, whose names begin otherwise.
const NEXT: &str = "next";

fn source() -> SourceId {
    SourceId::new("folders")
}

fn checkpoint(item: &str, at: i64) -> Checkpoint {
    Checkpoint {
        source: source(),
        item: item.to_owned(),
        state: Some(at.to_string().into_bytes()),
    }
}

fn read(checkpoint: &Checkpoint) -> Option<i64> {
    std::str::from_utf8(checkpoint.state.as_deref()?)
        .ok()?
        .parse()
        .ok()
}

/// The folders this process has looked at, each with when a request that names it is a
/// reason to look again; `None` is never. Without this, whoever works on as requests
/// come goes through every folder there is with each of them.
#[derive(Default)]
pub struct Looked(Mutex<HashMap<String, Option<i64>>>);

impl Looked {
    /// Leaves in `named` those to look at.
    fn leave_new(&self, named: &mut Named, now: i64) {
        let looked = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        named
            .folders
            .retain(|folder, used| match looked.get(folder) {
                Some(again) if !used.anew => again.is_some_and(|again| is_due(again, now)),
                _ => true,
            });
    }

    fn remember<'k>(&self, folders: impl Iterator<Item = &'k Known>, now: i64) {
        let mut looked = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        for known in folders {
            let is_gone = |look: &FolderObservation| look.state == FolderState::Gone;
            let is_gone = known.last.as_ref().is_some_and(is_gone);
            let again = is_gone.then_some(now + GONE_AGAIN);
            looked.insert(known.folder.clone(), again);
        }
    }
}

/// What is known about one folder.
struct Known {
    folder: String,
    last: Option<FolderObservation>,
    /// The last time it was looked at, if there was nothing to store then.
    tried: Option<i64>,
}

impl Known {
    /// From when on it should be looked at. `None`: not before a request names it.
    fn due(&self) -> Option<i64> {
        let stored = self.last.as_ref().map(|look| look.at.0);
        let looked = stored.max(self.tried);
        match (&self.last, looked) {
            (Some(look), _) if look.state == FolderState::Gone => None,
            (Some(_), Some(at)) => Some(at + LOOK_AGAIN),
            (None, Some(at)) => Some(at + TRY_AGAIN),
            (_, None) => Some(i64::MIN),
        }
    }
}

/// Whether something due at `due` is to be done `now`. A time further off than any
/// that is ever set was set by a clock that was wrong.
fn is_due(due: i64, now: i64) -> bool {
    due <= now || due > now + LOOK_AGAIN
}

impl Engine<'_> {
    /// Has every folder that was never looked at be due with the next work, whoever does it. For
    /// whoever stored requests by themselves: nothing else tells that they name new folders.
    pub fn look_soon(&self, ledger: &mut dyn Ledger) -> StoreResult<()> {
        let batch = Batch {
            checkpoints: vec![checkpoint(NEXT, i64::MIN)],
            ..Batch::default()
        };
        ledger.apply(batch, self.rules).map(drop)
    }

    /// Looks at the folders that are due, for about as long as `most`, and returns
    /// how many are left.
    pub(crate) fn look_at_folders(
        &self,
        ledger: &mut dyn Ledger,
        agent: &ProviderId,
        mut named: Named,
        most: Duration,
        progress: &mut dyn FnMut(Progress),
        news: &mut News,
    ) -> StoreResult<usize> {
        let UtcMs(now) = self.clock.now();
        self.looked.leave_new(&mut named, now);
        let next = ledger.checkpoints(&source(), Some(&[PathBuf::from(NEXT)]))?;
        let next = next.first().and_then(read);
        if named.folders.is_empty() && next.is_some_and(|next| !is_due(next, now)) {
            return Ok(0);
        }

        let mut folders = self.known_folders(ledger)?;
        let is_due = |known: &Known| match (named.folders.get(&known.folder), known.due()) {
            (Some(used), _) if used.anew => true,
            (_, Some(due)) => is_due(due, now),
            (used, None) => used.is_some(),
        };
        // The ones in use first: they are still there, and the next question is
        // likely about them.
        folders.sort_by_key(|known| {
            let newest = named.folders.get(&known.folder).map(|used| used.newest);
            std::cmp::Reverse((is_due(known), newest))
        });
        let due = folders.iter().filter(|known| is_due(known)).count();
        let (done, found) = if due == 0 {
            (0, 0)
        } else {
            progress(Progress::Looking { folders: due });
            self.look_at(ledger, agent, &mut folders[..due], now, most)?
        };
        // Only what a look found out can give a project another name. Nearly every look finds
        // its folder as it was (each is looked at once a day, and whenever a session begins in
        // it), and told as news that had the widgets' file read its 90 days again.
        news.looked += found;

        let left = due - done;
        if left == 0 {
            let there = folders.iter();
            let there = there.filter(|known| named.folders.contains_key(&known.folder));
            self.looked.remember(there, now);
        }
        let soonest = if left > 0 {
            i64::MIN
        } else {
            let times = folders.iter().filter_map(Known::due);
            times.min().unwrap_or(now + LOOK_AGAIN)
        };
        if next != Some(soonest) {
            ledger.apply(
                Batch {
                    checkpoints: vec![checkpoint(NEXT, soonest)],
                    ..Batch::default()
                },
                self.rules,
            )?;
        }
        Ok(left)
    }

    /// The folders of this machine: what is in one of another machine's only that
    /// machine can tell.
    fn known_folders(&self, ledger: &dyn Ledger) -> StoreResult<Vec<Known>> {
        let mut tried: HashMap<_, _> = ledger
            .checkpoints(&source(), None)?
            .into_iter()
            .filter_map(|checkpoint| Some((read(&checkpoint)?, checkpoint.item)))
            .map(|(at, item)| (item, at))
            .collect();
        let folders = self.store.folders()?.value.into_iter();
        Ok(folders
            .filter(|folder| folder.writer == *self.store.id())
            .map(|mut folder| Known {
                tried: tried.remove(&folder.folder),
                last: folder.looks.pop(),
                folder: folder.folder,
            })
            .collect())
    }

    /// Several looks at a time. Returns how many folders were looked at and how many of them
    /// were found otherwise than before, and leaves in each what is known of it now.
    fn look_at(
        &self,
        ledger: &mut dyn Ledger,
        agent: &ProviderId,
        due: &mut [Known],
        now: i64,
        most: Duration,
    ) -> StoreResult<(usize, usize)> {
        let until = now.saturating_add(i64::try_from(most.as_millis()).unwrap_or(i64::MAX));
        let names: Vec<_> = due.iter().map(|known| known.folder.clone()).collect();
        let turn = AtomicUsize::new(0);
        let cores = thread::available_parallelism().map_or(1, usize::from);
        let lookers = (cores / 2).clamp(1, MOST_LOOKERS).min(names.len());
        let (send, receive) = mpsc::channel();
        let look = |send: mpsc::Sender<_>| {
            loop {
                let index = turn.fetch_add(1, Ordering::Relaxed);
                let at = self.clock.now();
                let Some(folder) = names.get(index).filter(|_| at.0 < until) else {
                    break;
                };
                let found = self.folders.look(agent, self.store.id(), at, folder);
                if send.send((index, at, found)).is_err() {
                    break; // the store took no more
                }
            }
        };
        thread::scope(|scope| {
            for _ in 0..lookers {
                let send = send.clone();
                scope.spawn(|| look(send));
            }
            drop(send);

            let (mut done, mut news) = (0, 0);
            let mut batch = Batch::default();
            for (index, at, found) in receive {
                done += 1;
                let known = &mut due[index];
                match found.filter(|look| is_news(known.last.as_ref(), look)) {
                    Some(look) => {
                        news += 1;
                        batch.facts.push(look.clone().into());
                        known.last = Some(look);
                    }
                    None => {
                        // A folder never looked at has no name yet but its path, whatever the
                        // look found: a project that is named by its path was left out of
                        // what was kept until now, and that is news. Once: the next
                        // look has a time to show.
                        if known.last.is_none() && known.tried.is_none() {
                            news += 1;
                        }
                        batch.checkpoints.push(checkpoint(&known.folder, at.0));
                        known.tried = Some(at.0);
                    }
                }
                if batch.facts.len() + batch.checkpoints.len() >= BATCH {
                    ledger.apply(std::mem::take(&mut batch), self.rules)?;
                }
            }
            ledger.apply(batch, self.rules)?;
            Ok((done, news))
        })
    }
}

/// Whether a look says anything that the last one did not.
fn is_news(last: Option<&FolderObservation>, look: &FolderObservation) -> bool {
    let Some(last) = last else { return true };
    let mut last = last.clone();
    last.at = look.at;
    last.provider.clone_from(&look.provider);
    // What could not be found out this time is not a change.
    if let (Some(then), Some(now)) = (&mut last.repository, &look.repository) {
        if now.first_commits.is_empty() {
            then.first_commits.clear();
        }
        if now.made.is_none() {
            then.made = None;
        }
    }
    last != *look
}

#[cfg(test)]
mod tests;
