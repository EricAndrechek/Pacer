//! What setup did, so that it can be undone, and so that an update knows what to renew.
//! Written before anything outside Pacer's own folder changes: whenever it is ended, what
//! was done is known.

use std::fs::{self, File, TryLockError};
use std::io::{self, ErrorKind};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use pacer_platform_native::files::{make_folder, put};
use pacer_source_claude::settings::Splice;
use pacer_update::Version;
use serde::{Deserialize, Serialize};

use super::carried;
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
    /// When the plugin was turned on, in milliseconds since 1970: a session that began
    /// after it and says nothing means that it does not work.
    pub readings_since: Option<i64>,
    /// The service is ours.
    pub service: bool,
    /// Lingering was off, and setup turned it on.
    pub lingering: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Copies {
    pub version: String,
    pub mark: String,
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
    /// Every change, in order. Besides what Pacer put there they hold only the space
    /// that was in its place.
    pub changes: Vec<Splice>,
}

impl Copies {
    pub fn of_this_program() -> Self {
        Self {
            version: VERSION.to_owned(),
            mark: carried::MARK.to_owned(),
        }
    }
}

impl Record {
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

/// Deletes the lock and the folder, if nothing else is left in it.
pub fn leave(data: &Path, only: File) {
    let files = fs::read_dir(data).into_iter().flatten().flatten();
    if files.map(|file| file.file_name()).all(|name| name == LOCK) {
        let _ = fs::remove_file(data.join(LOCK));
        let _ = fs::remove_dir(data);
    }
    drop(only);
}

/// Brings the copies that setup wrote to what this program carries, after an update. One
/// small file is read when there is nothing to do, so every command can ask for it: in a
/// container no daemon does.
///
/// Nothing is said when it fails. The old copies go on working, and `pacer doctor` sees
/// them.
pub fn refresh(data: &Path) {
    let _ = try_refresh(data);
}

fn try_refresh(data: &Path) -> io::Result<()> {
    let is_behind = |record: &Record| record.copies != Copies::of_this_program();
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
    carried::write(data)?;
    record.copies = Copies::of_this_program();
    record.write(data)
}
