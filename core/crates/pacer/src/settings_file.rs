//! The settings file (`core/docs/settings.md`, "The file"): what is set, in a file that
//! somebody can keep with their other settings, as in a dotfiles repository, and what they
//! change there taken in. [`form`] is what it looks like; here is how it and the store are
//! kept saying the same.
//!
//! The rules that everything else follows:
//!
//! - **No state that the file can be in takes back a setting.** A line that is missing,
//!   because somebody took it out, a tool put another file there, or it is not written yet, is
//!   written again from the store. Only `pacer config unset`, the app and the API take one back.
//!   A file that is not there, is empty, cannot be read or is being written changes nothing,
//!   and a line that cannot be used is left as it is.
//! - **Where nobody can say which is the later, the store's holds.** What a file says that
//!   Pacer has no record of fills only what the store has no word of.
//! - **And a no to telling Pacer's makers wins** wherever the order is unknown: a yes to it is
//!   taken in only as an edit of a file that Pacer saw say otherwise, and never where a file
//!   that Pacer wrote said yes before, which an older copy that was put back would say too.

mod form;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs::{self, File};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use pacer_api::{FileProblem, SettingsFile};
use pacer_daemon::Set;
use pacer_domain::settings::{SettingName, SettingValue, SpareFolders};
use pacer_engine::{NEVER, settings_here};
use pacer_platform_native::files::{Kept, OwnPlace, make_folder, put};
use pacer_platform_native::{Locations, SystemClock};
use pacer_ports::{Clock, Store, StoreResult, WriterRole};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use toml_edit::DocumentMut;

use crate::open::{Pacer, locations, trial};
use crate::reports::{self, Told};

/// In Pacer's data folder: each file as Pacer last read or wrote it, by where it is. What is
/// different in one now somebody else changed. Read again at each look, as every program that
/// changes a setting keeps the file where no daemon of its version does.
const LAST: &str = "settings-file.json";

/// Files that are remembered, the last first: one for each place that a daemon or a shell with
/// other variables named.
const KEPT_FILES: usize = 16;

/// What is being written in parts, as by an editor or a tool that writes it bit by bit, is not
/// taken in until it has stayed the same this long.
const SETTLE: Duration = Duration::from_secs(1);

/// Held while one program compares the two, and turns the switches of reports.
const LOCK: &str = "settings-file.lock";

/// For whoever writes the store, before what was changed in the file is stored.
const PATIENCE: Duration = Duration::from_secs(10);

/// Folders with more in them than this are not watched, as a dotfiles repository that a link
/// leads into: the look every minute finds what changed there.
const MOST_FOLDERS: usize = 64;

const NOT_TEXT: &str = "It is not text in UTF-8, so nothing in it is taken in.";

/// The file and the store of one computer.
pub struct Keeping {
    here: Locations,
    store: Arc<dyn Store>,
    /// What was said of the file the last time, for a look that finds nothing new.
    shown: Option<SettingsFile>,
    told: Told,
    /// Of this computer, where a test says it.
    named: Option<String>,
    settle: Duration,
    /// Done between the two reads of a file that is to be taken in, where a test says it.
    #[cfg(test)]
    meanwhile: Option<Box<dyn FnMut() + Send>>,
    /// Done after the record of what is about to be written and before the file is, where a
    /// test says it.
    #[cfg(test)]
    before_write: Option<Box<dyn FnMut() + Send>>,
}

/// Of every file that Pacer has a record of.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Records {
    files: Vec<Last>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Last {
    /// Where the file is, after every link, which is what a record is of: a link that leads
    /// elsewhere now has another file, and nothing that it lacks or has says anything of this
    /// one.
    real: PathBuf,
    /// The disk it is on, which can be another one at the same place.
    #[serde(default)]
    device: Option<u64>,
    /// The name of this computer's table in it.
    computer: String,
    text: String,
    /// The switches of reports that a file Pacer wrote here said yes to, at any write. A yes
    /// in the file again after a no cannot be told from an older copy of it that was put back,
    /// as from somebody's dotfiles, so it is not taken in: they stay off.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    wrote_yes: BTreeSet<String>,
    /// Those of them that a yes was not taken in for, which is said at their lines until the
    /// file is changed again or they are turned on.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    held_off: BTreeSet<String>,
    /// What was about to be put in its place. A file that says this is one Pacer wrote, whose
    /// record a Pacer that ended between the two writes did not make: not somebody's change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    writing: Option<String>,
}

impl Keeping {
    pub fn new(here: Locations, store: Arc<dyn Store>) -> Self {
        Self {
            here,
            store,
            shown: None,
            told: Told::default(),
            named: None,
            settle: SETTLE,
            #[cfg(test)]
            meanwhile: None,
            #[cfg(test)]
            before_write: None,
        }
    }

    /// With what else in this process turns the copy of the switches of reports: the
    /// daemon's API.
    pub fn sharing(mut self, told: Told) -> Self {
        self.told = told;
        self
    }

    #[cfg(test)]
    fn called(mut self, name: &str) -> Self {
        self.named = Some(name.to_owned());
        self
    }

    /// Without waiting for a file to stay as it is, but doing `meanwhile` between the two reads.
    #[cfg(test)]
    fn meanwhile(mut self, meanwhile: impl FnMut() + Send + 'static) -> Self {
        self.settle = Duration::ZERO;
        self.meanwhile = Some(Box::new(meanwhile));
        self
    }

    /// Doing `before_write` between the record of a write and the write.
    #[cfg(test)]
    fn before_write(mut self, before_write: impl FnMut() + Send + 'static) -> Self {
        self.before_write = Some(Box::new(before_write));
        self
    }

    /// Takes in what changed in the file, with `set`, writes what the store says in its
    /// place, and brings the switches of reports to what the store says. `said`: the store's
    /// settings may have changed since the last look.
    pub fn look(&mut self, said: bool, set: Set<'_>) -> SettingsFile {
        // Pacer's folder is gone, as with a disk that was taken away, and the daemon ends:
        // nobody makes a folder where it was, which a file written now could.
        if !self.here.data.is_dir() {
            return self.shown.clone().unwrap_or_else(|| self.shown());
        }
        let lock = lock(&self.here.data);
        // Before, for what an earlier Pacer said that is to be written, and after, for what
        // was changed in the file.
        reports::follow_store(&self.here, self.store.as_ref(), &self.told, &mut *set);
        let shown = self.follow(said, &mut *set);
        reports::follow_store(&self.here, self.store.as_ref(), &self.told, set);
        drop(lock);
        self.shown = Some(shown.clone());
        shown
    }

    /// This computer's table, by the name that Pacer shows it by.
    fn computer(&self) -> String {
        let named = this_computer(self.named.clone());
        named.unwrap_or_else(|| self.store.id().to_string())
    }

    /// What makes a table of the file this computer's ([`form::ID`]).
    fn id(&self) -> String {
        table_id(self.store.as_ref())
    }

    fn shown(&self) -> SettingsFile {
        SettingsFile {
            path: self.here.settings.display().to_string(),
            ..SettingsFile::default()
        }
    }

    /// As they are on the disk now. One that cannot be read is none: then the file only fills
    /// what the store has no word of.
    fn records(&self) -> Records {
        records(&self.here.data)
    }

    /// The record of the file at `place`, which is on `disk`.
    fn last(&self, place: &OwnPlace, disk: Option<u64>) -> Option<Last> {
        let mut all = self.records().files.into_iter();
        let mut last = all.find(|last| {
            last.real == place.path && (place.text.is_none() || last.device == disk)
        })?;
        if let Some(writing) = last.writing.take()
            && place.text.as_deref() == Some(writing.as_bytes())
        {
            last.text = writing;
        }
        Some(last)
    }

    fn remember(&self, last: Last) {
        let mut records = self.records();
        if records.files.first() == Some(&last) {
            return;
        }
        records.files.retain(|it| it.real != last.real);
        records.files.insert(0, last);
        records.files.truncate(KEPT_FILES);
        if let Ok(text) = serde_json::to_vec(&records) {
            // Not written, the next look takes in again what it took in now, which changes
            // nothing that was not changed since.
            let _ = put(&self.here.data.join(LAST), &text, 0o600);
        }
    }

    /// Whether the file is still as it was read, a moment later. Each look that takes in
    /// something waits for that, as a tool that is writing it may have stopped half way, and
    /// what is not there yet would seem to be taken out.
    fn is_settled(&mut self, place: &OwnPlace) -> bool {
        SystemClock.sleep(self.settle);
        #[cfg(test)]
        if let Some(meanwhile) = self.meanwhile.as_mut() {
            meanwhile();
        }
        let again = OwnPlace::of(&self.here.settings);
        again.is_ok_and(|again| again.path == place.path && again.text == place.text)
    }

    fn follow(&mut self, said: bool, set: Set<'_>) -> SettingsFile {
        let mut shown = self.shown();
        let (computer, id) = (self.computer(), self.id());
        let place = match OwnPlace::of(&self.here.settings) {
            Ok(place) => place,
            Err(why) => {
                shown.trouble = Some(format!("Pacer cannot read it: {why}."));
                return shown;
            }
        };
        let text = match place.text.clone().map(String::from_utf8) {
            None => None,
            Some(Ok(text)) => Some(text),
            Some(Err(_)) => {
                shown.trouble = Some(NOT_TEXT.to_owned());
                return shown;
            }
        };
        // Only of the same file is it known what was changed in it since. One that a link leads
        // to now, or one on another disk, is another file, as one from another computer with
        // somebody's dotfiles: it has no record.
        let disk = device(&place.path);
        let last = self.last(&place, disk);
        let stored = match stored(self.store.as_ref()) {
            Ok(stored) => stored,
            Err(error) => {
                shown.trouble = Some(format!("The store could not be read: {error}."));
                return shown;
            }
        };
        // A store that has nothing of this computer yet, as one that was made anew, may take
        // the table of this computer's name as its own, whoever's store it was.
        let may_adopt = !stored.has_own;
        let mine = form::mine(
            text.as_deref().unwrap_or_default(),
            &id,
            &computer,
            may_adopt,
        );
        let is_as_last = last
            .as_ref()
            .is_some_and(|last| Some(&last.text) == text.as_ref() && last.computer == mine.called);
        if is_as_last
            && !said
            && let Some(shown) = &self.shown
        {
            return shown.clone();
        }
        let is_new = text.as_deref().is_none_or(|text| text.trim().is_empty());
        let text = text.unwrap_or_default();
        let read_as = mine.name.clone();
        let found = match is_new {
            true => form::Found::default(),
            false => match form::read(&text, &read_as) {
                Ok(found) => found,
                Err(problem) => {
                    shown.problems.push(problem);
                    return shown;
                }
            },
        };
        let is_changed = last.as_ref().is_none_or(|last| last.text != text);
        let last_yes = last.as_ref().map(|last| last.wrote_yes.clone());
        let mut wrote_yes = last_yes.unwrap_or_default();
        let mut held_off = match (is_changed, &last) {
            (false, Some(last)) => last.held_off.clone(),
            _ => BTreeSet::new(),
        };
        if is_changed && found.says_anything {
            let before = last.as_ref().map(|last| before(last, &id, &mine));
            let (changes, put_back) = changes(&found, before.as_ref(), &stored, &wrote_yes);
            held_off = put_back;
            if !changes.is_empty() {
                // What is written meanwhile is read at the next look.
                if !self.is_settled(&place) {
                    shown.problems = found.problems;
                    return shown;
                }
                if let Err(error) = set(changes) {
                    shown.problems = found.problems;
                    shown.trouble = Some(format!(
                        "What was changed in it could not be stored: {error}. It is tried again."
                    ));
                    return shown;
                }
            }
        }
        let stored = match self::stored(self.store.as_ref()) {
            Ok(stored) => stored,
            Err(error) => {
                shown.trouble = Some(format!("The store could not be read: {error}."));
                return shown;
            }
        };
        // One that somebody turned on since, as at the app's switch, is on: nothing more is said.
        held_off.retain(|key| {
            stored
                .values
                .get(key)
                .is_some_and(|said| !is_yes(&said.value))
        });
        // What a new file starts with, or one that has nothing but comments: those stay at
        // the top, where they are.
        let start = match (is_new, found.says_anything) {
            (true, _) => Some(format!("{}\n", form::HEADER)),
            (false, false) => Some(text.clone() + if text.ends_with("\n\n") { "" } else { "\n" }),
            (false, true) => None,
        };
        let mut document = match start {
            Some(_) => DocumentMut::new(),
            // Read once already.
            None => text.parse().unwrap_or_default(),
        };
        if mine.name != mine.called {
            form::rename(&mut document, &mine.name, &mine.called);
        }
        write(&mut document, &found, &stored, &read_as, &mine.called);
        form::claim(&mut document, &mine.called, &id, mine.adopts);
        let new = match &start {
            Some(_) if document.is_empty() && !is_new => text.clone(),
            Some(_) if document.is_empty() => form::HEADER.to_owned(),
            Some(start) => format!("{start}{document}"),
            None => document.to_string(),
        };
        shown.problems = found.problems;
        // Where it is now that it is there: a folder that was made for it, or one that the name
        // only leads to, is named as the next look names it.
        let real = |place: &Path| fs::canonicalize(place).unwrap_or_else(|_| place.to_owned());
        // The switches of reports that `text` says yes to.
        let yes = |text: &str| {
            let said = form::read(text, &mine.called).unwrap_or_default();
            let said = said.values.into_values();
            let yes = said.filter(|said| is_switch(&said.name) && is_yes(&said.value));
            yes.map(|said| said.name.key()).collect::<Vec<_>>()
        };
        let mut is_written = false;
        let is_same = new == text && place.text.is_some();
        // First what is about to be written, then the file, then that it was. Ended between
        // the two, as a daemon that was stopped is, the record said what the file said before,
        // and the next look took what this wrote for somebody's change: a setting made since
        // was taken back by a file that said what was set before it (2026-12-24). Also where the
        // file is not there: records outlive it, and the record of the file that was there
        // before would match the one that this makes. Of a file that is not there the record
        // has no disk, so nothing that is there later matches it, and a Pacer that ended
        // before the last record has the store hold, which loses nothing.
        if !is_same {
            let at = real(&place.path);
            self.remember(Last {
                device: device(&at),
                real: at,
                computer: mine.called.clone(),
                text: text.clone(),
                wrote_yes: wrote_yes.iter().cloned().chain(yes(&new)).collect(),
                held_off: held_off.clone(),
                writing: Some(new.clone()),
            });
        }
        let kept = match is_same {
            true => text,
            false => match self.replace(&place, &new) {
                Ok(()) => {
                    is_written = true;
                    new
                }
                // Somebody is writing it: what they wrote is read next.
                Err(Kept::Changed) => return shown,
                Err(why) => {
                    shown.trouble = Some(format!("Pacer cannot write it: {why}."));
                    text
                }
            },
        };
        shown
            .problems
            .extend(form::taken(&kept, &id, &computer, &mine.called));
        let now = form::read(&kept, &mine.called).unwrap_or_default();
        if is_written {
            wrote_yes.extend(yes(&kept));
        }
        for key in &held_off {
            let said = stored.values.get(key).map(|said| &said.name);
            let line = now.lines.get(key).copied().unwrap_or(1);
            shown
                .problems
                .extend(said.map(|name| form::put_back(name, line)));
        }
        let real = real(&place.path);
        self.remember(Last {
            device: device(&real),
            real,
            computer: mine.called,
            text: kept,
            wrote_yes,
            held_off,
            writing: None,
        });
        shown
    }

    fn replace(&mut self, place: &OwnPlace, new: &str) -> Result<(), Kept> {
        #[cfg(test)]
        if let Some(before_write) = self.before_write.as_mut() {
            before_write();
        }
        if place.text.is_none()
            && let Some(folder) = place.path.parent()
        {
            make_folder(folder)?;
        }
        place.replace(Some(new.as_bytes()))
    }

    /// The folders to hear of changes in.
    fn folders(&self) -> Vec<PathBuf> {
        let named = self.here.settings.parent().map(Path::to_path_buf);
        let real = fs::canonicalize(&self.here.settings).ok();
        let real = real.and_then(|real| real.parent().map(Path::to_path_buf));
        let mut folders: Vec<_> = named.into_iter().chain(real).collect();
        folders.dedup();
        folders.retain(|folder| is_small(folder));
        folders
    }

    fn names(&self) -> Vec<OsString> {
        let real = fs::canonicalize(&self.here.settings).ok();
        let names = [Some(self.here.settings.as_path()), real.as_deref()];
        let mut names: Vec<_> = names
            .into_iter()
            .flatten()
            .filter_map(|path| path.file_name().map(ToOwned::to_owned))
            .collect();
        names.dedup();
        names
    }
}

impl pacer_daemon::SettingsFile for Keeping {
    fn folders(&self) -> Vec<PathBuf> {
        Keeping::folders(self)
    }

    fn names(&self) -> Vec<OsString> {
        Keeping::names(self)
    }

    fn look(&mut self, said: bool, set: Set<'_>) -> Option<SettingsFile> {
        Some(Keeping::look(self, said, set))
    }
}

/// Whether there are few enough folders in it to watch each.
fn is_small(folder: &Path) -> bool {
    let mut left = vec![folder.to_path_buf()];
    let mut seen = 0;
    while let Some(folder) = left.pop() {
        seen += 1;
        if seen > MOST_FOLDERS {
            return false;
        }
        let Ok(inside) = fs::read_dir(&folder) else {
            continue;
        };
        let inside = inside.flatten();
        let folders = inside.filter(|it| it.file_type().is_ok_and(|kind| kind.is_dir()));
        left.extend(folders.map(|it| it.path()));
    }
    seen > 0 && folder.is_dir()
}

/// Waits for whoever else compares the two. Without a lock, as in a folder where nothing may
/// be written, it goes on: nothing else would write there either.
fn lock(data: &Path) -> Option<File> {
    let mut options = File::options();
    options.create(true).append(true);
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(data.join(LOCK)).ok()?;
    file.lock().ok()?;
    Some(file)
}

/// What the store says of those that are in the file.
struct Stored {
    /// What holds that somebody said, by name.
    values: BTreeMap<String, form::Said>,
    /// Every name of which there is a word, also one that took it back.
    words: BTreeSet<String>,
    /// Whether there is a word of one of this computer alone.
    has_own: bool,
}

fn stored(store: &dyn Store) -> StoreResult<Stored> {
    let mut stored = Stored {
        values: BTreeMap::new(),
        words: BTreeSet::new(),
        has_own: false,
    };
    for (name, change) in settings_here(store)? {
        if !form::is_in_file(&name) {
            continue;
        }
        stored.has_own |= name.is_of_this_computer();
        stored.words.insert(name.key());
        if let Some(value) = change.value {
            stored.values.insert(name.key(), form::Said { name, value });
        }
    }
    Ok(stored)
}

/// What makes a table of the file a computer's: the id of its store, and which file that
/// store is in. A store that was copied keeps its id, and the copy is another computer's
/// (`core/docs/record-format.md`, `machine`), so the file tells them apart as the store's
/// records do.
fn table_id(store: &dyn Store) -> String {
    let file = store.file();
    let made = file
        .as_ref()
        .and_then(|file| file.made)
        .map(|made| made.0.to_string());
    let inode = file
        .and_then(|file| file.inode)
        .map(|inode| inode.to_string());
    let parts = [Some(store.id().to_string()), made, inode];
    parts.into_iter().flatten().collect::<Vec<_>>().join(".")
}

/// What the file said the last time. Of a table that is not this computer's now, or was not
/// then, what was in it says nothing about what is in this one's.
fn before(last: &Last, id: &str, now: &form::Mine) -> BTreeMap<String, form::Said> {
    let was = form::mine(&last.text, id, &last.computer, false);
    let Ok(found) = form::read(&last.text, &was.name) else {
        return BTreeMap::new();
    };
    let is_same = was.is_there
        && now.is_there
        && (was.name == now.name || (was.is_claimed && now.is_claimed));
    let values = found.values.into_iter();
    let values = values.filter(|(_, said)| is_same || !said.name.is_of_this_computer());
    values.collect()
}

/// The disk a file is on, where it is there.
fn device(path: &Path) -> Option<u64> {
    fs::metadata(path).ok().map(|found| found.dev())
}

/// What to store of what is in the file: what is in it that the store says otherwise, and
///
/// - **with a record** of the file (`before`), only what is different from the last time,
///   which somebody changed or added since;
/// - **without one,** only what the store has no word of, as nobody can say which is the
///   later: the store's holds. But a no to telling Pacer's makers wins, also over a yes in the
///   store.
///
/// A yes to that is taken in only with a record, where the file said otherwise, and not where
/// the store says no and a file that Pacer wrote said yes before (`wrote_yes`): an older copy
/// that was put back, as from dotfiles, would say that too. Those are the second of the two,
/// and stay off. A no is taken in wherever it is new. And nothing that is not there takes
/// anything back: a line that is gone is written again.
fn changes(
    found: &form::Found,
    before: Option<&BTreeMap<String, form::Said>>,
    stored: &Stored,
    wrote_yes: &BTreeSet<String>,
) -> (Vec<(SettingName, Option<Value>)>, BTreeSet<String>) {
    let (mut changes, mut put_back) = (vec![], BTreeSet::new());
    for (key, said) in &found.values {
        let now = stored.values.get(key);
        let is_other = now.is_none_or(|now| !form::same(&now.value, &said.value));
        let is_switch = is_switch(&said.name);
        let is_new = match before {
            Some(before) => before
                .get(key)
                .is_none_or(|was| !form::same(&was.value, &said.value)),
            None if is_switch => !is_yes(&said.value),
            None => !stored.words.contains(key),
        };
        // Where the store has no word of it, it is on already, which a yes stored changes
        // nothing of.
        let is_put_back =
            is_switch && is_yes(&said.value) && now.is_some() && wrote_yes.contains(key);
        if is_other && is_new && is_put_back {
            put_back.insert(key.clone());
        } else if is_other && is_new {
            changes.push((said.name.clone(), Some(said.value.clone())));
        }
    }
    (changes, put_back)
}

/// One of the two switches of reports.
fn is_switch(name: &SettingName) -> bool {
    matches!(
        name,
        SettingName::TelemetryCrashes | SettingName::TelemetryUsage
    )
}

/// What turns a switch of reports on: any other value is off.
fn is_yes(value: &Value) -> bool {
    *value == Value::Bool(true)
}

/// Writes what the store says where the file says something else, as little as can be. What
/// the store has no word of at all, as a yes that was not taken in, is left as it is.
fn write(
    document: &mut DocumentMut,
    found: &form::Found,
    stored: &Stored,
    read_as: &str,
    computer: &str,
) {
    let (words, stored) = (&stored.words, &stored.values);
    let mut names: Vec<_> = stored.values().chain(found.values.values()).collect();
    // Those of every computer first, as a new file has them.
    names.sort_by_key(|said| (said.name.is_of_this_computer(), said.name.key()));
    names.dedup_by_key(|said| said.name.key());
    for said in names {
        let key = said.name.key();
        let (Some(read), Some(path)) = (
            form::place(&said.name, read_as),
            form::place(&said.name, computer),
        ) else {
            continue;
        };
        if found.is_blocked(&read) {
            continue;
        }
        match (stored.get(&key), found.values.get(&key)) {
            (Some(now), Some(there)) if form::same(&now.value, &there.value) => {}
            (Some(now), _) => form::put(document, &path, &now.value),
            (None, Some(_)) if words.contains(&key) => form::take(document, &path),
            (None, _) => {}
        }
    }
}

/// For a command, where no daemon of this version keeps the file: takes in what changed in
/// it, and writes what the store says. Called before and after a command changes a setting,
/// so that what was typed is the latest.
pub fn keep(pacer: &Pacer) -> Option<SettingsFile> {
    let here = locations().ok()?;
    // A daemon that answers, of another version, keeps another file than this shell names: that
    // one is not written as well, nor the store changed by what is in this one.
    let theirs = pacer_client::settings_file(&pacer.data);
    if theirs.is_some_and(|theirs| elsewhere(&here.settings, &theirs.path).is_some()) {
        return Some(looked_at(pacer));
    }
    let mut keeping = Keeping::new(here, Arc::clone(&pacer.store) as Arc<dyn Store>);
    let engine = pacer.engine();
    let mut set = |changes: Vec<(SettingName, Option<Value>)>| {
        let done = engine.change_all(&changes, WriterRole::Command, PATIENCE, &NEVER);
        done.map(drop)
    };
    Some(keeping.look(true, &mut set))
}

/// How it stands with the file, for a command: where a daemon of this version keeps it, only
/// read; else kept from here.
pub fn follow(pacer: &Pacer) -> Option<SettingsFile> {
    match pacer.has_own_daemon() {
        true => Some(looked_at(pacer)),
        false => keep(pacer),
    }
}

/// What the daemon says of the file, which it keeps; or, from one that does not say, what can
/// be said of it here without changing it or the store. Where this shell would name another
/// file, as with other variables than the daemon was started with, that is said too: nothing
/// is written to that one.
fn looked_at(pacer: &Pacer) -> SettingsFile {
    let Ok(here) = locations() else {
        return SettingsFile::default();
    };
    if let Some(mut theirs) = pacer_client::settings_file(&pacer.data) {
        if let Some(warning) = elsewhere(&here.settings, &theirs.path) {
            theirs.trouble = Some(match theirs.trouble {
                Some(trouble) => format!("{warning} {trouble}"),
                None => warning,
            });
        }
        return theirs;
    }
    let keeping = Keeping::new(here, Arc::clone(&pacer.store) as Arc<dyn Store>);
    let mut shown = keeping.shown();
    let place = match OwnPlace::of(&keeping.here.settings) {
        Ok(place) => place,
        Err(why) => {
            shown.trouble = Some(format!("Pacer cannot read it: {why}."));
            return shown;
        }
    };
    let Some(text) = place.text.as_ref() else {
        return shown;
    };
    let Ok(text) = std::str::from_utf8(text) else {
        shown.trouble = Some(NOT_TEXT.to_owned());
        return shown;
    };
    let id = keeping.id();
    let mine = form::mine(text, &id, &keeping.computer(), false);
    match form::read(text, &mine.name) {
        Ok(found) => shown.problems = found.problems,
        Err(problem) => shown.problems = vec![problem],
    }
    if let Err(why) = place.can_change() {
        shown.trouble = Some(format!("Pacer cannot write it: {why}."));
    }
    shown
}

/// For `pacer setup --remove`: the file goes if it is still only what Pacer started it with,
/// and its folder if that is then empty. Nobody said anything there, so it is part of what
/// setup made, and "everything as it was" holds. A file with a setting in it, or a word of
/// somebody's own, or a link, is theirs and stays: it may be in their dotfiles.
pub fn remove_if_untouched(here: &Locations) {
    let path = &here.settings;
    let is_file = fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file());
    let text = fs::read_to_string(path).unwrap_or_default();
    let is_untouched = is_file && text.trim_end() == form::HEADER.trim_end();
    if is_untouched
        && fs::remove_file(path).is_ok()
        && let Some(folder) = path.parent()
    {
        let _ = fs::remove_dir(folder);
    }
}

/// For the daemon, before a switch of reports is turned off at its API: it is off in the copy
/// beside the store when this returns, whatever becomes of the change and whatever the thread
/// that keeps the file is doing. Under the lock, or a look that read the copy before could
/// write it back on after.
pub fn turning_off(here: &Locations, name: &SettingName) {
    let lock = lock(&here.data);
    reports::lower(here, name);
    drop(lock);
}

/// For the daemon, after a switch of reports was changed at its API: the copy of that one is
/// what the store says before that is answered, off or on.
pub fn switch_changed(here: &Locations, store: &dyn Store, told: &Told, name: &SettingName) {
    let lock = lock(&here.data);
    reports::follow_switch(here, store, told, name);
    drop(lock);
}

/// Brings the switches of reports to what the store says now, after a command changed them.
#[cfg(feature = "online")]
pub fn follow_switches(pacer: &Pacer, here: &Locations) {
    let lock = lock(&here.data);
    let mut nothing = |_: Vec<(SettingName, Option<Value>)>| Ok(());
    reports::follow_store(here, pacer.store.as_ref(), &Told::default(), &mut nothing);
    drop(lock);
}

/// Each, as a command says it.
pub fn problems(file: &SettingsFile) -> Vec<String> {
    let mut lines: Vec<_> = file.trouble.iter().cloned().collect();
    lines.extend(file.problems.iter().map(
        |FileProblem {
             line,
             name,
             problem,
         }| {
            match name {
                Some(name) => format!("Line {line}, {name}: {problem}."),
                None => format!("Line {line}: {problem}."),
            }
        },
    ));
    lines
}

/// What somebody calls this computer, or what a test calls it (`named`).
fn this_computer(named: Option<String>) -> Option<String> {
    let named = named.or_else(|| trial("COMPUTER"));
    let named = named.or_else(|| crate::setup::machine().name);
    let named = named.map(|name| name.trim().to_owned());
    named.filter(|name| !name.is_empty())
}

fn records(data: &Path) -> Records {
    let text = fs::read(data.join(LAST)).ok();
    let records = text.and_then(|text| serde_json::from_slice(&text).ok());
    records.unwrap_or_default()
}

/// The folders whose work waits for spare capacity (`spare.folders`), as this computer's table
/// in the file has them: for a gate that cannot read the store, where they are kept otherwise.
/// `None` where the file cannot be read either, or names none. Which table it is the store
/// would say; without it, each that Pacer called this computer's counts.
pub fn spare_folders(here: &Locations) -> Option<Vec<String>> {
    let text = fs::read_to_string(&here.settings).ok()?;
    let mut names: BTreeSet<_> = this_computer(None).into_iter().collect();
    names.extend(records(&here.data).files.into_iter().map(|it| it.computer));
    let named = |computer: &String| {
        let mut found = form::read(&text, computer).ok()?;
        let said = found.values.remove(&SettingName::SpareFolders.key())?;
        Some(SpareFolders::read(&said.value).ok()?.folders)
    };
    let folders: Vec<_> = names.iter().filter_map(named).flatten().collect();
    (!folders.is_empty()).then_some(folders)
}

/// Where it is now, for `pacer config path`: where a daemon answers, the one it keeps, with a
/// sentence where this shell would name another.
pub fn path() -> Result<(String, Option<String>), crate::Failure> {
    let here = locations()?;
    Ok(match pacer_client::settings_file(&here.data) {
        Some(theirs) => {
            let warning = elsewhere(&here.settings, &theirs.path);
            (theirs.path, warning)
        }
        None => (here.settings.display().to_string(), None),
    })
}

/// Where the daemon keeps another file than the one this shell would.
fn elsewhere(here: &Path, theirs: &str) -> Option<String> {
    let here = here.display().to_string();
    (here != theirs).then(|| {
        format!(
            "The daemon keeps this one, as it was started with other variables than this shell \
             has, which would name {here}."
        )
    })
}
