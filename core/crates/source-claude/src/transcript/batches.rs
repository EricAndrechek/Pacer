//! Files to batches: several read at once, in memory that does not grow with them.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fs::File;
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::thread;

use pacer_domain::{Fact, FactKey, WriterId};
use pacer_ports::{Batch, Checkpoint, Pass, Portion, SourceError, Stop, Why};

use super::checkpoint::{Saved, SoFar, Stamp};
use super::desktop::Records;
use super::files::Transcript;
use super::lines::{Found, Lines};
use super::places::is_there;
use super::reader::{Owners, Reader};
use super::source;

/// A batch is handed over when it holds this many facts…
const FACTS: usize = 2000;
/// …or the checkpoints of this many files. Most files are small and unchanged, and
/// storing each on its own would take longer than reading them.
const FILES: usize = 500;

/// How many threads may read at once, and from when on they do.
#[derive(Debug, Clone, Copy)]
pub struct Readers {
    pub most: usize,
    /// With less than this to read, in bytes, one reads alone.
    pub from: u64,
}

impl Readers {
    /// Below this many files with news, starting threads takes longer than reading.
    const FILES: usize = 8;

    /// A long history is worth the threads. What agents write between two looks is not, in
    /// however many files: one thread reads this much in a few hundredths of a second. And
    /// each thread hands over a batch of its own, which is stored on its own: thirty agents
    /// with a line each had the store write the same dozen pages four times at every look.
    pub const A_LONG_HISTORY: u64 = 4 * 1024 * 1024;

    fn are_many(self, news: &[News]) -> bool {
        let to_read = || news.iter().map(News::to_read).fold(0, u64::saturating_add);
        self.most > 1 && news.len() >= Self::FILES && to_read() >= self.from
    }
}

/// What every reader needs.
#[derive(Clone, Copy)]
pub struct With<'a> {
    pub writer: &'a WriterId,
    pub records: &'a Records,
}

type Out<'a> = &'a mut dyn FnMut(Batch) -> Result<(), Stop>;

/// Reads what is new in `files`. The facts are the same in whatever order and by
/// however many readers the files are read, because nothing is carried from one
/// file to another; copies of one request in two of them are for the store to merge.
pub fn read(
    files: &[Transcript],
    from: &[Checkpoint],
    with: With,
    readers: Readers,
    out: Out,
) -> Result<Pass, SourceError> {
    let known: HashMap<&str, &[u8]> = from
        .iter()
        .filter_map(|known| Some((known.item.as_str(), known.state.as_deref()?)))
        .collect();
    let news = files
        .iter()
        .filter_map(|file| News::of(file, &known, with.records));
    let news: Vec<_> = news.collect();
    if readers.are_many(&news) {
        return share(&news, readers.most, with, out);
    }
    let mut gathered = Gathered::new(with, news.len());
    for news in &news {
        gathered.read(news, out)?;
    }
    gathered.finish(out)
}

/// A file with something to read, and where reading it stopped.
struct News<'a> {
    file: &'a Transcript,
    item: String,
    saved: Option<Saved>,
}

impl<'a> News<'a> {
    /// `None` when nothing was written since it was read, unless it is known only now whose
    /// session it is.
    fn of(file: &'a Transcript, known: &HashMap<&str, &[u8]>, records: &Records) -> Option<Self> {
        // A name that is no text is at worst shared by two files, and each then
        // finds that the other's place is not its own.
        let item = file.path.to_string_lossy().into_owned();
        let saved = known
            .get(item.as_str())
            .and_then(|state| Saved::read(state));
        match saved {
            Some(saved) if saved.stamp == file.stamp && !is_named(&saved.so_far, records) => None,
            saved => Some(Self { file, item, saved }),
        }
    }

    /// How many bytes, if it is still the file that was read.
    fn to_read(&self) -> u64 {
        let size = self.file.stamp.size;
        let read = self.saved.as_ref().map_or(0, |saved| saved.offset);
        size.checked_sub(read).unwrap_or(size)
    }
}

fn is_named(so_far: &SoFar, records: &Records) -> bool {
    let session = so_far.desktop.as_ref();
    let nameless = session.filter(|session| session.nobody_since.is_some());
    nameless.is_some_and(|it| records.account(&it.session).is_some())
}

fn share(news: &[News], readers: usize, with: With, out: Out) -> Result<Pass, SourceError> {
    let next = AtomicUsize::new(0);
    // One waiting for each reader: more would only hold memory.
    let (send, receive) = sync_channel(readers);
    thread::scope(|scope| {
        let threads: Vec<_> = (0..readers)
            .map(|_| {
                let (send, next) = (send.clone(), &next);
                scope.spawn(move || read_some(news, next, with, &send))
            })
            .collect();
        drop(send);
        let mut stopped = false;
        for batch in receive {
            if out(batch).is_err() {
                // Leaving the loop closes the channel, and each reader then finds
                // that nobody takes its next batch.
                stopped = true;
                break;
            }
        }
        let mut pass = Pass::default();
        for thread in threads {
            match thread.join() {
                Ok(Ok(some)) => pass += some,
                Ok(Err(_)) => stopped = true,
                Err(_) => {
                    return Err(SourceError::Failed {
                        what: "reading transcripts",
                        code: None,
                    });
                }
            }
        }
        if stopped {
            Err(SourceError::Stopped)
        } else {
            Ok(pass)
        }
    })
}

fn read_some(
    news: &[News],
    next: &AtomicUsize,
    with: With,
    send: &SyncSender<Batch>,
) -> Result<Pass, SourceError> {
    let mut out = |batch| send.send(batch).map_err(|_| Stop);
    let mut gathered = Gathered::new(with, news.len());
    while let Some(news) = news.get(next.fetch_add(1, Ordering::Relaxed)) {
        gathered.read(news, &mut out)?;
    }
    gathered.finish(&mut out)
}

/// What one reader has read and not handed over yet.
struct Gathered<'a> {
    with: With<'a>,
    facts: Vec<Fact>,
    /// Where in `facts` each is. A streamed answer is several lines, and all but
    /// the kept copy would only be stored to be replaced.
    places: HashMap<FactKey, usize>,
    checkpoints: Vec<Checkpoint>,
    gaps: Vec<pacer_ports::Gaps>,
    /// Files that were finished, of all that any reader has.
    portion: Portion,
    pass: Pass,
    /// What the last file was read in, for the next ([`Lines::resume_in`]).
    buffer: Vec<u8>,
}

impl<'a> Gathered<'a> {
    fn new(with: With<'a>, of: usize) -> Self {
        Self {
            with,
            facts: Vec::new(),
            places: HashMap::new(),
            checkpoints: Vec::new(),
            gaps: Vec::new(),
            portion: Portion { files: 0, of },
            pass: Pass::default(),
            buffer: Vec::new(),
        }
    }

    /// Reads one file to its end. One that cannot be read is counted and left for the
    /// next time, and does not keep the others from being read.
    fn read(&mut self, news: &News, out: Out) -> Result<(), Stop> {
        let (mut lines, mut so_far) = match open(news, std::mem::take(&mut self.buffer)) {
            Ok(Some(opened)) => opened,
            Ok(None) => return Ok(()),
            Err(error) => {
                match is_there(&error) {
                    true => self.pass.unread += 1,
                    false => self.pass.gone += 1,
                }
                return Ok(());
            }
        };
        // What the store knows of a file that is read from its start was of another one, or
        // was found by another version.
        let mut told = (lines.offset() > 0).then(|| so_far.gaps.clone());
        so_far.gaps.forget_unfinished();
        let written = news.file.stamp.written();
        let owners = Owners {
            place: news.file.account.as_ref(),
            records: Some(self.with.records),
        };
        let part = &news.file.part;
        let mut reader = Reader::new(self.with.writer, part, owners, written, so_far);
        reader.name_late();
        loop {
            // Until its end is reached, what is saved must not say that the file
            // needs no look. What was read before a disk failed is still right.
            let (more, stamp) = match lines.next_line() {
                Ok(Some(Found::Line(line))) => {
                    reader.line(line);
                    (true, Stamp::default())
                }
                Ok(Some(Found::TooLong)) => {
                    reader.gap(None, Why::Broken);
                    (true, Stamp::default())
                }
                Ok(None) => {
                    if lines.is_unfinished() {
                        let gaps = &mut reader.so_far.gaps;
                        gaps.add(written.slot(), Why::Unfinished, None);
                    }
                    (false, news.file.stamp)
                }
                Err(_) => {
                    self.pass.unread += 1;
                    (false, Stamp::default())
                }
            };
            for fact in reader.facts.drain(..) {
                self.take(fact);
            }
            let full = self.facts.len() >= FACTS;
            if full || !more {
                let saved = Saved::new(lines.offset(), lines.tail(), stamp, reader.so_far.clone());
                self.checkpoints.push(Checkpoint {
                    source: source(),
                    item: news.item.clone(),
                    state: Some(saved.write()),
                });
                // Stored with how far it was read, as reading goes on from both.
                let gaps = &reader.so_far.gaps;
                if told.as_ref() != Some(gaps) {
                    self.gaps.push(gaps.of(&news.item));
                    told = Some(gaps.clone());
                }
            }
            self.portion.files += usize::from(!more);
            if full || self.checkpoints.len() >= FILES {
                self.hand_over(out)?;
            }
            if !more {
                break;
            }
        }
        self.pass += reader.pass();
        self.buffer = lines.into_buffer();
        Ok(())
    }

    fn take(&mut self, fact: Fact) {
        match self.places.entry(fact.key()) {
            Entry::Occupied(place) => {
                let kept = &mut self.facts[*place.get()];
                *kept = kept.clone().merge(fact);
            }
            Entry::Vacant(place) => {
                place.insert(self.facts.len());
                self.facts.push(fact);
            }
        }
    }

    fn hand_over(&mut self, out: Out) -> Result<(), Stop> {
        self.places.clear();
        out(Batch {
            facts: std::mem::take(&mut self.facts),
            checkpoints: std::mem::take(&mut self.checkpoints),
            gaps: std::mem::take(&mut self.gaps),
            portion: Some(Portion {
                files: std::mem::take(&mut self.portion.files),
                ..self.portion
            }),
            ..Batch::default()
        })
    }

    fn finish(mut self, out: Out) -> Result<Pass, SourceError> {
        if !self.checkpoints.is_empty() {
            self.hand_over(out)?;
        }
        Ok(self.pass)
    }
}

/// The file at the place reading stopped, or at its start when it is no longer the
/// file that was read: shorter, or with other bytes before that place.
/// Read in `buffer`, which the file before it was read in.
fn open(news: &News, mut buffer: Vec<u8>) -> io::Result<Option<(Lines<File>, SoFar)>> {
    let mut file = File::open(&news.file.path)?;
    if let Some(saved) = &news.saved {
        match Lines::resume_in(file, saved.offset, buffer)? {
            Some(lines) if lines.tail() == saved.tail => {
                return Ok(Some((lines, saved.so_far.clone())));
            }
            Some(lines) => buffer = lines.into_buffer(),
            None => buffer = Vec::new(),
        }
        file = File::open(&news.file.path)?;
    }
    Ok(Lines::resume_in(file, 0, buffer)?.map(|lines| (lines, SoFar::default())))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::super::files::find;
    use super::super::places::Root;
    use super::super::testing::Folder;
    use super::*;

    /// What a read of these files says: how many facts, and which files it is done
    /// with.
    fn read_all(
        files: &[Transcript],
        from: &[Checkpoint],
        readers: usize,
    ) -> (usize, Vec<String>, [u64; 2]) {
        let (mut facts, mut items) = (0, Vec::new());
        let writer = WriterId::new("w1");
        let with = With {
            writer: &writer,
            records: &Records::default(),
        };
        let readers = Readers {
            most: readers,
            from: 0,
        };
        let pass = read(files, from, with, readers, &mut |batch| {
            facts += batch.facts.len();
            items.extend(batch.checkpoints.into_iter().map(|done| done.item));
            Ok(())
        });
        items.sort();
        let pass = pass.unwrap();
        (facts, items, [pass.unread, pass.gone])
    }

    #[test]
    fn a_file_that_is_gone_or_closed_by_the_time_it_is_read_stops_no_other() {
        let folder = Folder::new();
        let line = |id: usize| {
            format!(
                r#"{{"type":"assistant","timestamp":"2026-03-01T12:00:00.000Z","sessionId":"s","requestId":"r{id}","cwd":"/work","version":"1","message":{{"id":"m{id}","model":"model-a","stop_reason":"end_turn","usage":{{"input_tokens":1,"output_tokens":1}}}}}}"#
            ) + "\n"
        };
        for id in 0..20 {
            folder.file(&format!("acme/s/subagents/{id}.jsonl"), line(id));
        }
        let roots = [Root::of_projects(folder.path().to_owned())];
        let mut files = find(&roots, None).transcripts;
        fs::remove_file(&files[3].path).unwrap();
        // A folder where the file was: it can be opened and not be read.
        fs::remove_file(&files[7].path).unwrap();
        fs::create_dir(&files[7].path).unwrap();
        for readers in [1, 4] {
            let (facts, items, not_read) = read_all(&files, &[], readers);
            assert_eq!((facts, not_read), (18, [1, 1]));
            assert!(!items.contains(&files[3].path.display().to_string()));
        }

        // One left unread is not taken for done: it is tried again.
        let unread = files.swap_remove(7);
        let writer = WriterId::new("w1");
        let mut saved = Vec::new();
        let one = std::slice::from_ref(&unread);
        let mut keep = |batch: Batch| {
            saved.extend(batch.checkpoints);
            Ok(())
        };
        let with = With {
            writer: &writer,
            records: &Records::default(),
        };
        let alone = Readers { most: 1, from: 0 };
        read(one, &[], with, alone, &mut keep).unwrap();
        fs::remove_dir(&unread.path).unwrap();
        fs::write(&unread.path, line(99)).unwrap();
        assert_eq!(read_all(one, &saved, 1).0, 1);
    }

    /// On a machine with many cores too.
    #[test]
    fn a_line_in_each_of_many_files_is_one_batch() {
        let folder = Folder::new();
        for id in 0..30 {
            let line = r#"{"type":"user","timestamp":"2026-03-01T12:00:00.000Z"}"#;
            folder.file(&format!("acme/s{id}.jsonl"), format!("{line}\n"));
        }
        let roots = [Root::of_projects(folder.path().to_owned())];
        let files = find(&roots, None).transcripts;
        let writer = WriterId::new("w1");
        let with = With {
            writer: &writer,
            records: &Records::default(),
        };
        let readers = Readers {
            most: 8,
            from: Readers::A_LONG_HISTORY,
        };
        let mut batches = Vec::new();
        read(&files, &[], with, readers, &mut |batch| {
            batches.push(batch.checkpoints.len());
            Ok(())
        })
        .unwrap();
        assert_eq!(batches, [30]);
    }

    /// However long they are, only what is new in them counts.
    #[test]
    fn several_read_at_once_where_there_is_much_to_read() {
        let folder = Folder::new();
        let each = Readers::A_LONG_HISTORY / 8;
        for id in 0..8 {
            folder.file(&format!("acme/s{id}.jsonl"), String::new());
        }
        let path = |id: usize| folder.path().join(format!("acme/s{id}.jsonl"));
        let long = |id| {
            let file = fs::OpenOptions::new().write(true).open(path(id)).unwrap();
            file.set_len(each).unwrap();
        };
        (0..8).for_each(long);
        let roots = [Root::of_projects(folder.path().to_owned())];
        let files = find(&roots, None).transcripts;
        let are_many = |files: &[Transcript], read: u64, most: usize| {
            let news = files.iter().map(|file| News {
                file,
                item: String::new(),
                saved: Some(Saved::new(
                    read,
                    String::new(),
                    Stamp::default(),
                    SoFar::default(),
                )),
            });
            let from = Readers::A_LONG_HISTORY;
            Readers { most, from }.are_many(&news.collect::<Vec<_>>())
        };
        assert!(are_many(&files, 0, 4));
        assert!(!are_many(&files, 0, 1));
        assert!(!are_many(&files[1..], 0, 4));
        assert!(!are_many(&files, 1, 4));
        assert!(!are_many(&files, each, 4));
        // Shorter than what was read of it, it is another file, and read from its start.
        assert!(are_many(&files, each + 1, 4));
    }
}
