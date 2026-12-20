//! What a command, or a daemon that is about to end, leaves for the daemon to send: a line
//! in a file. Nobody waits for anything, and without a daemon the file only fills up to
//! its limit.

use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::crash::Crash;
use crate::feedback::Feedback;
use crate::problem::Noticed;
use crate::words::{Command, PauseEnd};

const FILE: &str = "noted.jsonl";

/// For the runs of commands, about a thousand. The rest is for what is seldom and matters
/// more.
const MOST_OF_RUNS: u64 = 48 * 1024;
const MOST: u64 = 96 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Note {
    Crash(Crash),
    Problem(Noticed),
    Feedback(Feedback),
    Ran(Ran),
    Pause(PauseEnd),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ran {
    pub command: Command,
    pub exit: u8,
    /// How long it took, for those where somebody waits for the answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ms: Option<u64>,
}

impl Note {
    /// Under the switch for crashes, and not the one for usage.
    pub fn is_of_crashes(&self) -> bool {
        matches!(self, Self::Crash(_) | Self::Problem(_) | Self::Feedback(_))
    }
}

/// One line, written at once, so that those of two programs do not mix. There must be such
/// a folder: the daemon makes it, and where none ever ran there is nothing to note.
pub fn note(folder: &Path, note: &Note) -> io::Result<()> {
    let path = folder.join(FILE);
    let most = if note.is_of_crashes() {
        MOST
    } else {
        MOST_OF_RUNS
    };
    if fs::metadata(&path).is_ok_and(|found| found.len() >= most) {
        return Ok(());
    }
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut line = serde_json::to_vec(note)?;
    line.push(b'\n');
    options.open(path)?.write_all(&line)
}

/// Those that nobody has taken yet. `taken` is how often that was done, and is to be one
/// more once what was read here is written down, with it and in one step: so each is taken
/// once, whenever this is ended.
pub fn take(folder: &Path, taken: u64) -> io::Result<Vec<Note>> {
    // Left by somebody who was ended after writing it down.
    remove(&numbered(folder, taken))?;
    let mine = numbered(folder, taken + 1);
    if !mine.exists() {
        match fs::rename(folder.join(FILE), &mine) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(vec![]),
            renamed => renamed?,
        }
    }
    Ok(read(&fs::read(&mine)?))
}

/// Whether there is something to take.
pub fn any(folder: &Path, taken: u64) -> bool {
    folder.join(FILE).exists() || numbered(folder, taken + 1).exists()
}

/// Those there are, without taking them.
pub fn look(folder: &Path, taken: u64) -> Vec<Note> {
    let files = [numbered(folder, taken + 1), folder.join(FILE)];
    let texts = files.iter().filter_map(|file| fs::read(file).ok());
    texts.flat_map(|text| read(&text)).collect()
}

/// A line that cannot be read is one of another version, or was cut by a full disk.
fn read(text: &[u8]) -> Vec<Note> {
    let lines = text.split(|byte| *byte == b'\n');
    let notes = lines.filter_map(|line| serde_json::from_slice(line).ok());
    notes.collect()
}

fn numbered(folder: &Path, number: u64) -> PathBuf {
    folder.join(format!("noted-{number}.jsonl"))
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Folder, a_crash};

    fn ran(exit: u8) -> Note {
        Note::Ran(Ran {
            command: Command::of("gate"),
            exit,
            ms: None,
        })
    }

    #[test]
    fn each_note_is_taken_once_whenever_it_is_ended() {
        let folder = Folder::new();
        assert_eq!(take(&folder, 0).unwrap(), []);
        note(&folder, &ran(0)).unwrap();
        note(&folder, &ran(10)).unwrap();
        assert_eq!(look(&folder, 0), [ran(0), ran(10)]);
        assert_eq!(take(&folder, 0).unwrap(), [ran(0), ran(10)]);
        // Ended before it was written down, with one more since.
        note(&folder, &ran(20)).unwrap();
        assert_eq!(take(&folder, 0).unwrap(), [ran(0), ran(10)]);
        assert_eq!(look(&folder, 0), [ran(0), ran(10), ran(20)]);
        // Written down.
        assert_eq!(take(&folder, 1).unwrap(), [ran(20)]);
        assert_eq!(take(&folder, 2).unwrap(), []);
        assert!(!any(&folder, 2));
        assert_eq!(fs::read_dir(&*folder).unwrap().count(), 0);
    }

    #[test]
    fn the_file_is_bounded_and_runs_leave_room_for_a_crash() {
        let folder = Folder::new();
        for _ in 0..5_000 {
            note(&folder, &ran(0)).unwrap();
        }
        let size = || fs::metadata(folder.join(FILE)).unwrap().len();
        assert!(size() < MOST_OF_RUNS + 100);
        for _ in 0..1_000 {
            note(&folder, &Note::Crash(a_crash())).unwrap();
        }
        assert!((MOST..MOST + 8 * 1024).contains(&size()));
        let notes = take(&folder, 0).unwrap();
        assert!(notes.contains(&Note::Crash(a_crash())));
    }

    #[test]
    fn what_cannot_be_read_is_passed_over_and_without_a_folder_nothing_is_noted() {
        let folder = Folder::new();
        fs::write(
            folder.join(FILE),
            "{\"ran\":{\"command\":\"alice\",\"exit\":3}}\nnothing\n{\"later\":1}\n{\"ran",
        )
        .unwrap();
        let other = Note::Ran(Ran {
            command: Command::of("other"),
            exit: 3,
            ms: None,
        });
        assert_eq!(take(&folder, 0).unwrap(), [other]);
        assert!(note(&folder.join("none"), &ran(0)).is_err());
        assert!(!folder.join("none").exists());
    }
}
