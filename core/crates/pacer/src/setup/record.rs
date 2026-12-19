//! What setup did, so that it can be undone, and so that an update knows what to renew.
//! Written before anything outside Pacer's own folder changes: whenever it is ended, what
//! was done is known.

use std::collections::BTreeSet;
use std::fs::{self, File, TryLockError};
use std::io::{self, ErrorKind};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use pacer_platform_native::files::{OwnPlace, make_folder, put};
use pacer_source_claude::settings::{InPlace, Splice};
use pacer_update::Version;
use serde::{Deserialize, Serialize};

use super::mark::Mark;
use super::{carried, moment};
use crate::open::VERSION;

const FILE: &str = "setup.json";
const LOCK: &str = "setup.lock";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Record {
    /// Whose copies are in the data folder.
    pub copies: Copies,
    pub settings: Vec<SettingsFile>,
    /// The statusline step was offered, and this person said no.
    pub step_declined: bool,
    /// The same of the plugin that pauses work.
    pub agents_declined: bool,
    /// Claude Code is not to tell of its requests.
    pub requests_declined: bool,
    /// When the plugin was turned on, in milliseconds since 1970: a session that began
    /// after it and says nothing means that it does not work.
    pub readings_since: Option<i64>,
    /// The service is ours.
    pub service: bool,
    /// And so is the folder that others have theirs in too: `~/.config`, or on a Mac
    /// `~/Library/LaunchAgents`.
    pub made_config: bool,
    /// Lingering was off, and setup turned it on.
    pub lingering: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Copies {
    pub version: String,
    pub mark: String,
    /// The path of each below the data folder, and its mark. One with another mark is
    /// somebody's own by now. While they are being replaced, both marks are here.
    pub files: BTreeSet<(String, String)>,
}

/// A settings file that setup changed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SettingsFile {
    /// Where it is, with no link in its path.
    pub path: PathBuf,
    /// There was none.
    pub made_file: bool,
    /// Nor the folder it is in.
    pub made_folder: bool,
    /// The mode it had, if others could read it and setup has put a token there.
    pub mode: Option<u32>,
    /// Every change, in order. Besides what Pacer put there they hold only the space
    /// that was in its place.
    pub changes: Vec<Splice>,
}

/// What nobody but the owner may do.
const OTHERS: u32 = 0o077;

impl SettingsFile {
    /// The mode of this file once it is `new`: while a token of Pacer's is in it, it is for
    /// the person alone, and then as it was, unless somebody has changed that too.
    pub fn mode_for(&mut self, place: &OwnPlace, new: &InPlace) -> u32 {
        if new.sending.has_token() {
            if place.mode & OTHERS != 0 {
                self.mode = Some(place.mode);
            }
            return place.mode & !OTHERS;
        }
        let before = self.mode.take();
        let before = before.filter(|before| before & !OTHERS == place.mode);
        before.unwrap_or(place.mode)
    }
}

impl Copies {
    pub fn of_this_program() -> Self {
        Self {
            version: VERSION.to_owned(),
            mark: carried::MARK.to_owned(),
            files: carried::files()
                .into_iter()
                .map(|(path, text)| (path, mark(&text)))
                .collect(),
        }
    }

    /// Whether nobody has changed one. Those that are missing are only written again.
    fn are_as_written(&self, data: &Path) -> bool {
        self.files
            .iter()
            .all(|(path, _)| match fs::read(data.join(path)) {
                Ok(text) => self.files.contains(&(path.clone(), mark(&text))),
                Err(error) => error.kind() == ErrorKind::NotFound,
            })
    }
}

fn mark(text: &[u8]) -> String {
    Mark::new().add(text).text()
}

impl Record {
    /// Writes the copies of this program in the place of the ones there. Ended anywhere,
    /// it is known that all of them are Pacer's.
    pub fn bring_copies(&mut self, data: &Path) -> io::Result<()> {
        let new = Copies::of_this_program();
        self.copies.files.extend(new.files.iter().cloned());
        self.write(data)?;
        carried::write(data)?;
        moment("copies");
        self.copies = new;
        self.write(data)
    }

    /// `None` when there was no setup. One that cannot be read is one that says nothing:
    /// what is Pacer's is then found by looking.
    pub fn read(data: &Path) -> io::Result<Option<Self>> {
        match fs::read(data.join(FILE)) {
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            text => Ok(Some(serde_json::from_slice(&text?).unwrap_or_default())),
        }
    }

    pub fn write(&self, data: &Path) -> io::Result<()> {
        put(&data.join(FILE), &serde_json::to_vec_pretty(self)?, 0o600)
    }

    pub fn remove(data: &Path) -> io::Result<()> {
        match fs::remove_file(data.join(FILE)) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    pub fn file(&mut self, path: &Path) -> &mut SettingsFile {
        let at = self.settings.iter().position(|file| file.path == path);
        let at = at.unwrap_or_else(|| {
            self.settings.push(SettingsFile {
                path: path.to_owned(),
                ..SettingsFile::default()
            });
            self.settings.len() - 1
        });
        &mut self.settings[at]
    }
}

/// The right to change what setup writes, until it is dropped. `None` while another
/// Pacer has it.
pub fn only_one(data: &Path) -> io::Result<Option<File>> {
    let path = data.join(LOCK);
    loop {
        make_folder(data)?;
        let mut options = File::options();
        options.create(true).append(true).mode(0o600);
        let file = options.open(&path)?;
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Error(error)) => return Err(error),
        }
        // `leave` may have deleted it just now, and then this is the right to nothing.
        let (ours, there) = (file.metadata()?.ino(), fs::metadata(&path));
        if there.is_ok_and(|there| there.ino() == ours) {
            return Ok(Some(file));
        }
    }
}

/// Deletes the lock, and the folder if nothing else is in it. Whoever waits for this one
/// sees that it is gone and makes another.
pub fn leave(data: &Path, only: File) {
    let _ = fs::remove_file(data.join(LOCK));
    let _ = fs::remove_dir(data);
    drop(only);
}

/// Brings the copies that setup wrote to what this program carries, after an update. One
/// small file is read when there is nothing to do, so every command can ask for it: in a
/// container no daemon does.
///
/// If somebody has changed one, all of them stay: they belong together. Nothing is said of
/// that, nor when it fails. The old copies go on working, and `pacer doctor` sees them.
pub fn refresh(data: &Path) {
    let _ = try_refresh(data);
}

fn try_refresh(data: &Path) -> io::Result<()> {
    let is_behind =
        |record: &Record| record.copies.version != VERSION || record.copies.mark != carried::MARK;
    if !Record::read(data)?.as_ref().is_some_and(is_behind) {
        return Ok(());
    }
    let Some(_only) = only_one(data)? else {
        return Ok(());
    };
    // Read again: it may have been another one that had the right until now.
    let Some(mut record) = Record::read(data)?.filter(is_behind) else {
        return Ok(());
    };
    // Of two programs on one computer the newer one decides, or they would take turns.
    let version = |text: &str| text.parse::<Version>().ok();
    if version(&record.copies.version) > version(VERSION) {
        return Ok(());
    }
    if !record.copies.are_as_written(data) {
        return Ok(());
    }
    record.bring_copies(data)
}

#[cfg(test)]
mod tests {
    use std::{env, process};

    use super::*;

    const INDEX: &str = "plugins/.claude-plugin/marketplace.json";

    /// What version 0.0.1 would have left, with its own text in one file.
    fn with_an_older_one(name: &str) -> PathBuf {
        let data = env::temp_dir().join(format!("pacer-record-{}-{name}", process::id()));
        let _ = fs::remove_dir_all(&data);
        make_folder(&data).unwrap();
        let mut record = Record::default();
        record.bring_copies(&data).unwrap();
        fs::write(data.join(INDEX), "of 0.0.1").unwrap();
        record.copies.version = "0.0.1".to_owned();
        record.copies.files = [(INDEX.to_owned(), mark(b"of 0.0.1"))].into();
        record.write(&data).unwrap();
        data
    }

    fn is_of_this_program(data: &Path) -> bool {
        let record = Record::read(data).unwrap().unwrap();
        record.copies == Copies::of_this_program() && carried::is_written(data)
    }

    #[test]
    fn a_newer_version_brings_its_copies() {
        let data = with_an_older_one("newer");
        refresh(&data);
        assert!(is_of_this_program(&data));
        fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn what_somebody_changed_stays() {
        let data = with_an_older_one("changed");
        fs::write(data.join(INDEX), "my own").unwrap();
        let before = Record::read(&data).unwrap();
        refresh(&data);
        assert_eq!(fs::read_to_string(data.join(INDEX)).unwrap(), "my own");
        assert_eq!(Record::read(&data).unwrap(), before);
        fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn one_that_was_ended_halfway_is_finished() {
        let data = with_an_older_one("halfway");
        let mut record = Record::read(&data).unwrap().unwrap();
        let new = Copies::of_this_program().files;
        record.copies.files.extend(new);
        record.write(&data).unwrap();
        for old_or_new in ["of 0.0.1", &new_index()] {
            fs::write(data.join(INDEX), old_or_new).unwrap();
            refresh(&data);
            assert!(is_of_this_program(&data));
            record.write(&data).unwrap();
        }
        fs::remove_dir_all(data).unwrap();
    }

    fn new_index() -> String {
        let (_, text) = carried::files().swap_remove(0);
        String::from_utf8(text.into_owned()).unwrap()
    }
}
