//! What setup did, so that it can be undone, and so that an update knows what to renew.
//! Written before anything outside Pacer's own folder changes: whenever it is ended, what
//! was done is known.

use std::collections::BTreeSet;
use std::env;
use std::fs::{self, File, TryLockError};
use std::io::{self, ErrorKind};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use pacer_platform_native::files::{make_folder, put};
use pacer_source_claude::settings::Splice;
use pacer_update::Version;
use serde::{Deserialize, Serialize};

use super::carried::{self, Gate};
use super::mark::Mark;
use super::moment;
use super::service::own_path;
use crate::open::VERSION;

const FILE: &str = "setup.json";
const LOCK: &str = "setup.lock";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Record {
    /// Whose copies are in the data folder.
    pub copies: Copies,
    pub settings: Vec<SettingsFile>,
    /// Claude Code is not to tell of the limits.
    pub limits_declined: bool,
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
    /// The program that brought them, by the path of it that an update leaves in place (as
    /// Homebrew's link is, and not a version's own folder). Only that program renews them after
    /// an update: a build for development, a worktree's, or a second Pacer beside the first runs
    /// with the same data folder and must not put its own copies in the place of that one's.
    /// Empty in a record from before it was written down: then only setup brings them.
    pub program: String,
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
    /// Every change, in order. Besides what Pacer put there they hold only the space
    /// that was in its place.
    pub changes: Vec<Splice>,
}

impl Copies {
    pub fn of_this_program() -> Self {
        Self {
            version: VERSION.to_owned(),
            mark: carried::MARK.to_owned(),
            program: this_program().unwrap_or_default(),
            files: carried::files()
                .into_iter()
                .map(|(path, text)| (path, mark(&text)))
                .collect(),
        }
    }

    /// Whether they are this program's, brought by it: its version and files, and its path, by
    /// whatever name that was written down.
    pub fn are_of_this_program(&self) -> bool {
        let new = Self::of_this_program();
        (&self.version, &self.mark, &self.files) == (&new.version, &new.mark, &new.files)
            && is_this(&self.program)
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

/// The path of this program that is written down as whose the copies are.
fn this_program() -> Option<String> {
    own_path().ok()?.into_os_string().into_string().ok()
}

/// Whether `program`, written down before, leads to the file that runs now. After an update
/// in place it leads to the new one, and so does Homebrew's link.
fn is_this(program: &str) -> bool {
    let running = env::current_exe().and_then(fs::canonicalize);
    let there = fs::canonicalize(program);
    !program.is_empty() && matches!((running, there), (Ok(running), Ok(there)) if running == there)
}

impl Record {
    /// Writes the copies of this program in the place of the ones there. Ended anywhere,
    /// it is known that all of them are Pacer's.
    pub fn bring_copies(&mut self, data: &Path) -> io::Result<()> {
        self.bring_copies_and(data, carried::gate())
    }

    /// And `gate` beside the program, by the program whose copies they are now: as for the
    /// copies, a build for development or a second Pacer does not put its own in the place of
    /// that one's. Where it cannot be written, agents ask the program, as before; nothing is said.
    ///
    /// Where the program was moved, the one setup wrote beside it before is taken away, as no
    /// program is beside it now. Not where that program is still there: who runs it is still
    /// served by it.
    fn bring_copies_and(&mut self, data: &Path, gate: Option<Gate>) -> io::Result<()> {
        let new = Copies::of_this_program();
        let before = PathBuf::from(&self.copies.program);
        self.copies.files.extend(new.files.iter().cloned());
        self.write(data)?;
        carried::write(data)?;
        moment("copies");
        self.copies = new;
        self.write(data)?;
        if let Some(gate) = gate.filter(|_| is_this(&self.copies.program)) {
            let _ = gate.write();
            let is_gone = !before.as_os_str().is_empty() && !before.exists();
            match carried::gate_beside(&before) {
                Some(left) if is_gone && left != gate.path => {
                    let _ = carried::remove_gate(&left);
                }
                _ => {}
            }
        }
        Ok(())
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
/// Only the program that brought them does it (`Copies::program`): any other one that is run
/// with this data folder leaves them as they are. If somebody has changed one, all of them stay:
/// they belong together. Nothing is said of that, nor when it fails. The old copies go on
/// working, and `pacer doctor` sees them.
pub fn refresh(data: &Path) {
    let _ = try_refresh(data, carried::gate);
}

fn try_refresh(data: &Path, gate: impl FnOnce() -> Option<Gate>) -> io::Result<()> {
    // Its own path is looked at only when a version differs: most commands find none.
    let is_due = |record: &Record| {
        let copies = &record.copies;
        (copies.version != VERSION || copies.mark != carried::MARK) && is_this(&copies.program)
    };
    if !Record::read(data)?.as_ref().is_some_and(is_due) {
        return Ok(());
    }
    let Some(_only) = only_one(data)? else {
        return Ok(());
    };
    // Read again: it may have been another one that had the right until now.
    let Some(mut record) = Record::read(data)?.filter(is_due) else {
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
    record.bring_copies_and(data, gate())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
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

    /// A build for development, a worktree's, or a second Pacer beside the first: another
    /// program file than the one that brought the copies. And a record from before that was
    /// written down, whose copies are of nobody that is known.
    #[test]
    fn another_program_leaves_the_copies_alone() {
        for (name, program) in [("other", Some("pacer-of-another")), ("unknown", None)] {
            let data = with_an_older_one(name);
            let mut record = Record::read(&data).unwrap().unwrap();
            record.copies.program = match program {
                Some(file) => {
                    let file = data.join(file);
                    fs::write(&file, "another program").unwrap();
                    file.display().to_string()
                }
                None => String::new(),
            };
            record.write(&data).unwrap();
            let before = every_file(&data);
            refresh(&data);
            assert_eq!(every_file(&data), before, "{name}");
            fs::remove_dir_all(data).unwrap();
        }
    }

    /// `pacer-gate` of this version, as a release for Linux carries it, beside a program in a
    /// folder of `data`'s. A test is no program that has it beside itself (`gate_beside`).
    fn a_gate(data: &Path) -> Gate {
        let folder = data.join("bin");
        make_folder(&folder).unwrap();
        Gate {
            path: folder.join("pacer-gate"),
            program: b"#!/bin/sh\n# pacer-gate of this version\n",
        }
    }

    fn gate_there(data: &Path) -> Option<Vec<u8>> {
        fs::read(a_gate(data).path).ok()
    }

    #[test]
    fn setup_writes_the_gate_beside_the_program() {
        let data = with_an_older_one("gate-setup");
        let mut record = Record::read(&data).unwrap().unwrap();
        record.bring_copies_and(&data, Some(a_gate(&data))).unwrap();
        let gate = a_gate(&data);
        assert_eq!(gate_there(&data).as_deref(), Some(gate.program));
        let mode = fs::metadata(&gate.path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755, "anybody may run it, as the program");
        // Again, where somebody changed it or took away that it may be run.
        fs::set_permissions(&gate.path, fs::Permissions::from_mode(0o644)).unwrap();
        record.bring_copies_and(&data, Some(a_gate(&data))).unwrap();
        let mode = fs::metadata(&gate.path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
        fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn an_update_renews_the_gate() {
        let older = format!("of 0.0.1 … {} — …", carried::GATE_SAYS);
        for (name, before) in [("gate-older", Some(older.as_str())), ("gate-none", None)] {
            let data = with_an_older_one(name);
            let gate = a_gate(&data);
            if let Some(before) = before {
                fs::write(&gate.path, before).unwrap();
            }
            try_refresh(&data, || Some(a_gate(&data))).unwrap();
            assert_eq!(gate_there(&data).as_deref(), Some(gate.program), "{name}");
            assert!(is_of_this_program(&data));
            fs::remove_dir_all(data).unwrap();
        }
    }

    /// As `another_program_leaves_the_copies_alone`: nor does it write its own gate, which
    /// would be beside itself, and not beside the program whose copies they are.
    #[test]
    fn another_program_does_not_write_the_gate() {
        for (name, program, before) in [
            ("gate-other", Some("pacer-of-another"), Some("of 0.0.1")),
            ("gate-other-none", Some("pacer-of-another"), None),
            ("gate-unknown", None, Some("of 0.0.1")),
        ] {
            let data = with_an_older_one(name);
            let mut record = Record::read(&data).unwrap().unwrap();
            record.copies.program = match program {
                Some(file) => {
                    let file = data.join(file);
                    fs::write(&file, "another program").unwrap();
                    file.display().to_string()
                }
                None => String::new(),
            };
            record.write(&data).unwrap();
            let gate = a_gate(&data);
            if let Some(before) = before {
                fs::write(&gate.path, before).unwrap();
            }
            try_refresh(&data, || Some(a_gate(&data))).unwrap();
            let there = gate_there(&data);
            assert_eq!(there.as_deref(), before.map(str::as_bytes), "{name}");
            fs::remove_dir_all(data).unwrap();
        }
    }

    /// The program was moved, and setup is run from where it is now: what setup wrote beside it
    /// before goes, as nothing is beside it there. Beside one that is still there it stays.
    #[test]
    fn the_gate_beside_a_program_that_was_moved_goes() {
        for (name, is_there) in [("gate-moved", false), ("gate-two", true)] {
            let data = with_an_older_one(name);
            let old = data.join("old");
            make_folder(&old).unwrap();
            if is_there {
                fs::write(old.join("pacer"), "another program").unwrap();
            }
            let left = old.join("pacer-gate");
            fs::write(&left, format!("\x7fELF … {} — …", carried::GATE_SAYS)).unwrap();
            let mut record = Record::read(&data).unwrap().unwrap();
            record.copies.program = old.join("pacer").display().to_string();
            record.write(&data).unwrap();
            // As setup has it.
            let mut record = Record::read(&data).unwrap().unwrap();
            record.bring_copies_and(&data, Some(a_gate(&data))).unwrap();
            assert_eq!(left.exists(), is_there, "{name}");
            assert!(gate_there(&data).is_some());
            fs::remove_dir_all(data).unwrap();
        }
    }

    #[test]
    fn the_gate_goes_only_beside_a_program_that_it_finds() {
        for (program, gate) in [
            (
                "/home/me/.local/bin/pacer",
                Some("/home/me/.local/bin/pacer-gate"),
            ),
            (
                "/opt/homebrew/opt/pacer/bin/pacer",
                Some("/opt/homebrew/opt/pacer/bin/pacer-gate"),
            ),
            // Pacer.app has its own, inside what its signature covers.
            ("/Applications/Pacer.app/Contents/MacOS/pacerd", None),
            // Started by another name it finds no program beside itself, and every gate
            // asked of it would go ungated.
            ("/home/me/bin/pacer-0.2.0", None),
            ("/home/me/bin/my-pacer", None),
        ] {
            let beside = carried::gate_beside(Path::new(program));
            assert_eq!(beside.as_deref(), gate.map(Path::new), "{program}");
        }
    }

    #[test]
    fn only_the_gate_that_it_carries_is_taken_away() {
        let data = with_an_older_one("gate-remove");
        let gate = a_gate(&data);
        fs::write(&gate.path, "somebody's own").unwrap();
        gate.remove().unwrap();
        assert!(gate_there(&data).is_some());
        // Nor is it put in the place of somebody's own.
        gate.write().unwrap();
        assert_eq!(fs::read(&gate.path).unwrap(), b"somebody's own");
        fs::remove_file(&gate.path).unwrap();
        gate.write().unwrap();
        gate.remove().unwrap();
        assert_eq!(gate_there(&data), None);
        // Gone already: nothing to do.
        gate.remove().unwrap();
        // One of a version before, which an update has not replaced yet.
        let before = format!("\x7fELF of 0.0.1 … {} — …", carried::GATE_SAYS);
        fs::write(&gate.path, before).unwrap();
        gate.remove().unwrap();
        assert_eq!(gate_there(&data), None);
        fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn every_gate_says_what_tells_it_is_one() {
        let gate = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../gate/src/main.rs"));
        assert!(gate.unwrap().contains(carried::GATE_SAYS));
    }

    /// Below `folder`, each file with what is in it.
    fn every_file(folder: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut found = vec![];
        for entry in fs::read_dir(folder).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                found.extend(every_file(&path));
            } else {
                found.push((path.clone(), fs::read(&path).unwrap()));
            }
        }
        found.sort();
        found
    }

    fn new_index() -> String {
        let (_, text) = carried::files().swap_remove(0);
        String::from_utf8(text.into_owned()).unwrap()
    }
}
