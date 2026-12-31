//! The folder where the plugin and the statusline step leave what they saw.
//! `core/docs/inbox.md` is the whole agreement with them.

use std::fs::{self, DirBuilder, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::UNIX_EPOCH;

use pacer_domain::{AccountId, Fact, LimitReading, LoginsLeft, SourceId, UtcMs, WriterId};
use pacer_ports::{Batch, Checkpoint, Clock, Pass, SourceError, Stop, UsageSource, Wake};

use super::left::Left;
use super::{Decoder, Origin, Received, Said, Unused, plugin};

/// Younger than this, a file that cannot be read may be in the middle of being written,
/// and a statusline's stays where it is: the step looks there for what it last said, and
/// without it would write at every redraw.
const YOUNG_MS: i64 = 60_000;

/// Many times the longest message, so that nothing strange fills the memory.
const LONGEST: u64 = 1024 * 1024;

/// Files that a Pacer began to read and could not store, before no more are taken.
const MOST_TAKEN: usize = 2_000;

/// How long a message that only a newer Pacer can read waits for it.
const WAIT_FOR_UPDATE_MS: i64 = 30 * 24 * 3_600_000;

/// Counts what this process took, for names that no two files have.
static TAKEN: AtomicU64 = AtomicU64::new(0);

/// A process makes one and keeps it: it remembers what it stored, and stores no limit
/// again that did not move.
pub struct Inbox {
    folder: PathBuf,
    clock: Arc<dyn Clock>,
    writer: WriterId,
    left: Option<Arc<Left>>,
    /// None until something was stored.
    decoder: Mutex<Option<Decoder>>,
}

struct Waiting {
    path: PathBuf,
    from: Origin,
    written: UtcMs,
}

impl Waiting {
    /// A little after `now`, too: it may have been written since the clock was asked.
    fn is_young(&self, now: UtcMs) -> bool {
        (-YOUNG_MS..YOUNG_MS).contains(&(now.0 - self.written.0))
    }

    /// Whether the clock was ahead when it was written.
    fn is_ahead(&self, now: UtcMs) -> bool {
        self.written.0 >= now.0 + YOUNG_MS
    }

    /// Whether it is read where it is, for now.
    fn stays(&self, now: UtcMs) -> bool {
        self.from == Origin::Statusline && self.is_young(now)
    }
}

impl Inbox {
    /// What waits in `folder`, which is `inbox` in Pacer's data folder. `writer` is the
    /// store's id, which every fact from this machine carries.
    pub fn new(folder: PathBuf, writer: WriterId, clock: Arc<dyn Clock>) -> Self {
        Self {
            folder,
            clock,
            writer,
            left: None,
            decoder: Mutex::new(None),
        }
    }

    /// Tells it how to learn when this computer left each login that it was on before, as of a
    /// moment: a session that is on one still is then heard of again.
    #[must_use]
    pub fn and_left(
        mut self,
        left: impl Fn(UtcMs) -> LoginsLeft<AccountId> + Send + Sync + 'static,
    ) -> Self {
        self.left = Some(Arc::new(Left::new(self.clock.clone(), left)));
        self
    }

    /// Makes the folder, for its owner only. Its being there is what tells the plugin and
    /// the statusline step that there is a Pacer to write for, so only setup does this.
    pub fn make(&self) -> Result<(), SourceError> {
        make(&self.taken())
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// What was said last of the limits that have not moved since they were stored. That is in
    /// no store, so whoever answers from one has to be told when a limit was looked at last.
    pub fn said_again(&self) -> Vec<LimitReading> {
        let known = self.decoder.lock().unwrap_or_else(PoisonError::into_inner);
        let held = known.iter().flat_map(|decoder| decoder.seen.held());
        // Without a date it says nothing of when.
        held.filter(|reading| !reading.undated).cloned().collect()
    }

    /// What is in the messages that wait, for whoever cannot take them or should not, as
    /// another Pacer does. Every one there is now is in here, or in the store once this is
    /// done: it looks in the order that they move in, and they are deleted last.
    pub fn waiting(&self) -> Result<Vec<Fact>, SourceError> {
        let now = self.clock.now();
        let mut messages = vec![];
        for folder in [self.folder.clone(), self.taken()] {
            let files = match list(&folder) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                files => files.map_err(failed("reading the inbox"))?,
            };
            for file in files {
                // Gone since it was listed: it is in the next folder, or stored.
                if let Ok(message) = read(&file.path) {
                    messages.push((file, message));
                }
            }
        }
        let mut decoder = Decoder::new(self.writer.clone(), self.left.clone());
        let mut said = Said::default();
        for ((file, message), received) in in_order(messages, |(file, _)| file, now) {
            // Whoever takes them says what could not be read.
            let _ = decoder.read(file.from, &message, received, &mut said);
        }
        decoder.rest(&mut said);
        Ok(said.facts)
    }

    /// Whether messages wait for a newer Pacer than this.
    pub fn has_newer(&self) -> bool {
        list(&self.newer_than(plugin::FORM)).is_ok_and(|waiting| !waiting.is_empty())
    }

    /// Where a file goes that a Pacer has begun to read. What is found here was begun by
    /// one that did not finish, or is at it now: reading it again changes nothing.
    fn taken(&self) -> PathBuf {
        self.folder.join("taken")
    }

    /// Where messages wait that a Pacer could not read because they are newer than the
    /// `form` it knows. The first one that knows more finds them by that, and until then
    /// nobody reads them again.
    fn newer_than(&self, form: u64) -> PathBuf {
        self.folder.join(format!("newer-than-{form}"))
    }

    /// Keeps `messages` for a newer Pacer, and returns how many now wait.
    fn keep_for_newer(&self, messages: &[&Path], now: UtcMs) -> Result<u64, SourceError> {
        let folder = self.newer_than(plugin::FORM);
        if !messages.is_empty() {
            make(&folder)?;
        }
        for path in messages {
            // Another Pacer may have been quicker.
            let _ = fs::rename(path, folder.join(path.file_name().unwrap_or_default()));
        }
        let mut waiting = match list(&folder) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
            waiting => waiting.map_err(failed("reading the inbox"))?,
        };
        waiting.sort_by_key(|file| std::cmp::Reverse(file.written));
        let in_time = |file: &Waiting| now.0 - file.written.0 < WAIT_FOR_UPDATE_MS;
        let kept = waiting.iter().take(MOST_TAKEN).take_while(|it| in_time(it));
        let kept = kept.count();
        for file in &waiting[kept..] {
            let _ = fs::remove_file(&file.path);
        }
        Ok(kept as u64)
    }

    /// Makes what waits ours, so that a writer who uses a name again starts a new file.
    fn take(&self, now: UtcMs) -> Result<(), SourceError> {
        // Nothing has been stored for a long time. What comes now waits under its own
        // name, where it is written over, or this folder would grow without end.
        if list(&self.taken()).is_ok_and(|taken| taken.len() >= MOST_TAKEN) {
            return Ok(());
        }
        let mut waiting = list(&self.folder).map_err(failed("reading the inbox"))?;
        waiting.retain(|file| !file.stays(now));
        // What an older Pacer could not read.
        for form in 0..plugin::FORM {
            waiting.extend(list(&self.newer_than(form)).unwrap_or_default());
        }
        let mut made = false;
        for waiting in waiting {
            if !made {
                self.make()?;
                made = true;
            }
            // A name of its own: the same one may still be here from last time, even from
            // this very millisecond.
            let name = waiting.path.file_name().unwrap_or_default();
            let mut own = std::ffi::OsString::from(name);
            let nth = TAKEN.fetch_add(1, Ordering::Relaxed);
            own.push(format!(".{}.{}.{nth}", now.0, std::process::id()));
            match fs::rename(&waiting.path, self.taken().join(own)) {
                // Another Pacer was quicker.
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                moved => moved.map_err(failed("taking from the inbox"))?,
            }
        }
        Ok(())
    }
}

impl UsageSource for Inbox {
    fn id(&self) -> SourceId {
        SourceId::new("inbox")
    }

    fn wake(&self) -> Wake {
        if self.folder.is_dir() {
            Wake::Changes(vec![self.folder.clone()])
        } else {
            Wake::NotYet
        }
    }

    fn is_only_copy(&self) -> bool {
        true
    }

    /// No checkpoints: what was read is gone. `changed` is no help either, as there is
    /// never more here than a glance takes in.
    fn catch_up(
        &self,
        _changed: Option<&[PathBuf]>,
        _from: &[Checkpoint],
        out: &mut dyn FnMut(Batch) -> Result<(), Stop>,
    ) -> Result<Pass, SourceError> {
        if !self.folder.is_dir() {
            return Err(SourceError::Unavailable("no inbox"));
        }
        let now = self.clock.now();
        self.take(now)?;
        let mut files = match list(&self.taken()) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => vec![],
            taken => taken.map_err(failed("reading the inbox"))?,
        };
        let mut staying = list(&self.folder).map_err(failed("reading the inbox"))?;
        staying.retain(|file| file.stays(now));
        files.extend(staying);
        let files = in_order(files, |file| file, now);

        let mut known = self.decoder.lock().unwrap_or_else(PoisonError::into_inner);
        // Forgotten until these facts are stored, so that whatever goes wrong before, the
        // next pass tells them again.
        let before = known.take();
        // The first pass may be the only one: a command takes in what waits, answers and
        // ends. It says all it knows. Later ones keep the last repeat of a limit to
        // themselves until the limit moves.
        let is_first = before.is_none();
        let mut decoder =
            before.unwrap_or_else(|| Decoder::new(self.writer.clone(), self.left.clone()));
        let mut said = Said::default();
        let (mut done, mut newer) = (Vec::new(), Vec::new());
        for (file, received) in &files {
            let message = match read(&file.path) {
                // Another Pacer was quicker.
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                // Someone else's, after a `sudo claude`: it must not stay for ever.
                read => read.unwrap_or_default(),
            };
            let skipped = said.pass.skipped;
            match decoder.read(file.from, &message, *received, &mut said) {
                Err(Unused::Newer) => newer.push(&*file.path),
                Err(Unused::Unreadable) if file.is_young(now) => said.pass.skipped = skipped,
                _ if file.stays(now) => {}
                _ => done.push(&file.path),
            }
        }
        if is_first {
            decoder.rest(&mut said);
        }
        if !said.facts.is_empty() {
            out(Batch {
                facts: said.facts,
                only_copy: true,
                ..Batch::default()
            })?;
        }
        *known = Some(decoder);
        // Only now: until the facts are stored the files are the only copy.
        for path in done {
            let _ = fs::remove_file(path);
        }
        said.pass.newer = self.keep_for_newer(&newer, now)?;
        Ok(said.pass)
    }
}

/// For its owner only.
fn make(folder: &Path) -> Result<(), SourceError> {
    let mut builder = DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    let made = builder.create(folder);
    made.map_err(failed("making the inbox"))
}

/// The messages in a folder. Names from sources this version does not know stay where
/// they are, for one that does.
fn list(folder: &Path) -> io::Result<Vec<Waiting>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let from = if name.starts_with("plugin-") {
            Origin::Plugin
        } else if name.starts_with("statusline-") {
            Origin::Statusline
        } else if name.starts_with("usage-") {
            Origin::Usage
        } else {
            continue;
        };
        // Gone since it was listed: another Pacer was quicker.
        let Ok(about) = entry.metadata() else {
            continue;
        };
        if about.is_file() {
            found.push(Waiting {
                path: entry.path(),
                from,
                written: written(&about),
            });
        }
    }
    Ok(found)
}

/// `messages` in the order they were written, and when each came. Those of a clock that was
/// ahead are first: whatever the others say is known better. They are told apart by no more
/// than a moment, so that the last of them is the latest.
fn in_order<T>(
    mut messages: Vec<T>,
    file: impl Fn(&T) -> &Waiting,
    now: UtcMs,
) -> Vec<(T, Received)> {
    messages.sort_by(|a, b| {
        let key = |it: &T| (!file(it).is_ahead(now), file(it).written);
        let order = key(a).cmp(&key(b));
        order.then_with(|| file(a).path.cmp(&file(b).path))
    });
    let right = messages.iter().map(&file).find(|file| !file.is_ahead(now));
    // An answer is a little older than the file that tells of it.
    let before = right.map_or(now, |right| UtcMs(right.written.0 - YOUNG_MS));
    let count = messages.iter().filter(|it| file(it).is_ahead(now)).count() as i64;
    let messages = (1..).zip(messages);
    let all = messages.map(|(nth, message)| {
        let written = file(&message).written;
        let received = if file(&message).is_ahead(now) {
            let to_go = count - nth;
            Received {
                at: UtcMs(now.0 - to_go),
                ahead: Some(UtcMs(before.0 - to_go)),
            }
        } else {
            Received {
                at: written.min(now),
                ahead: None,
            }
        };
        (message, received)
    });
    all.collect()
}

/// To the second: in the part below, the step keeps a note of its own.
fn written(about: &fs::Metadata) -> UtcMs {
    let since = about
        .modified()
        .ok()
        .and_then(|at| at.duration_since(UNIX_EPOCH).ok());
    let seconds = since.and_then(|since| i64::try_from(since.as_secs()).ok());
    UtcMs(seconds.unwrap_or_default().saturating_mul(1000))
}

fn read(path: &Path) -> io::Result<Vec<u8>> {
    let mut message = Vec::new();
    File::open(path)?.take(LONGEST).read_to_end(&mut message)?;
    Ok(message)
}

fn failed(what: &'static str) -> impl Fn(io::Error) -> SourceError {
    move |error| SourceError::Failed {
        what,
        code: error.raw_os_error(),
    }
}

#[cfg(test)]
mod tests;
