//! The settings file (`core/docs/settings.md`, "The file"): what is set, in a file that
//! somebody can keep with their other settings, as in a dotfiles repository, and what they
//! change there taken in. [`form`] is what it looks like; here is how it and the store are
//! kept saying the same.
//!
//! The rule that everything else follows: no state that the file can be in, short of
//! somebody taking lines out of a file that can be read, takes back a setting. So a file that
//! is not there, is empty, cannot be read or is being written changes nothing, and a line that
//! cannot be used is left as it is.

mod form;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, File};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use pacer_api::{FileProblem, SettingsFile};
use pacer_daemon::Set;
use pacer_domain::settings::SettingName;
use pacer_engine::{NEVER, settings_here};
use pacer_platform_native::Locations;
use pacer_platform_native::files::{Kept, OwnPlace, make_folder, put};
use pacer_ports::{Store, StoreResult, WriterRole};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use toml_edit::DocumentMut;

use crate::open::{Pacer, locations, trial};
use crate::reports::{self, Told};

/// In Pacer's data folder: the file as Pacer last read or wrote it. What is different in it
/// now somebody else changed.
const LAST: &str = "settings-file.json";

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
    /// As it was when it was read last.
    last: Option<Last>,
    /// Whether that was read from the disk yet.
    has_read_last: bool,
    /// What was said of the file the last time, for a look that finds nothing new.
    shown: Option<SettingsFile>,
    told: Told,
    /// Of this computer, where a test says it.
    named: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Last {
    /// As the file is named, which may be a link.
    path: PathBuf,
    /// Where that led, and the disk it is on: a link that leads elsewhere now, or a disk that
    /// is another one, has another file, and nothing that it lacks says anything.
    #[serde(default)]
    real: Option<PathBuf>,
    #[serde(default)]
    device: Option<u64>,
    /// The name of this computer's table in it.
    computer: String,
    text: String,
}

impl Keeping {
    pub fn new(here: Locations, store: Arc<dyn Store>) -> Self {
        Self {
            here,
            store,
            last: None,
            has_read_last: false,
            shown: None,
            told: Told::default(),
            named: None,
        }
    }

    #[cfg(test)]
    fn called(mut self, name: &str) -> Self {
        self.named = Some(name.to_owned());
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
        reports::follow_store(&self.here, self.store.as_ref(), &mut self.told, &mut *set);
        let shown = self.follow(said, &mut *set);
        reports::follow_store(&self.here, self.store.as_ref(), &mut self.told, set);
        drop(lock);
        self.shown = Some(shown.clone());
        shown
    }

    /// This computer's table, by the name that Pacer shows it by.
    fn computer(&self) -> String {
        let named = self.named.clone().or_else(|| trial("COMPUTER"));
        let named = named.or_else(|| crate::setup::machine().name);
        let named = named.map(|name| name.trim().to_owned());
        let named = named.filter(|name| !name.is_empty());
        named.unwrap_or_else(|| self.store.id().to_string())
    }

    fn shown(&self) -> SettingsFile {
        SettingsFile {
            path: self.here.settings.display().to_string(),
            ..SettingsFile::default()
        }
    }

    fn last(&mut self) -> Option<Last> {
        if !self.has_read_last {
            let text = fs::read(self.here.data.join(LAST)).ok();
            self.last = text.and_then(|text| serde_json::from_slice(&text).ok());
            self.has_read_last = true;
        }
        self.last
            .clone()
            .filter(|last| last.path == self.here.settings)
    }

    fn remember(&mut self, last: Last) {
        if self.last.as_ref() == Some(&last) {
            return;
        }
        if let Ok(text) = serde_json::to_vec(&last) {
            // Not written, the next look takes in again what it took in now, which changes
            // nothing that was not changed since.
            let _ = put(&self.here.data.join(LAST), &text, 0o600);
        }
        self.last = Some(last);
    }

    fn follow(&mut self, said: bool, set: Set<'_>) -> SettingsFile {
        let mut shown = self.shown();
        let (computer, id) = (self.computer(), self.store.id().to_string());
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
        // Only of the same file can a line that is gone have been taken out. One that a link
        // leads to now, or one on another disk, is another file, as one from another computer
        // with somebody's dotfiles: what is in it is taken in, and nothing is taken back.
        let disk = device(&place.path);
        let last = self.last().filter(|last| {
            last.real.as_ref() == Some(&place.path) && (place.text.is_none() || last.device == disk)
        });
        let mine = form::mine(text.as_deref().unwrap_or_default(), &id, &computer);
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
        let stored = match stored(self.store.as_ref()) {
            Ok(stored) => stored,
            Err(error) => {
                shown.trouble = Some(format!("The store could not be read: {error}."));
                return shown;
            }
        };
        let is_changed = last.as_ref().is_none_or(|last| last.text != text);
        if is_changed && found.says_anything {
            let before = last.as_ref().map(|last| before(last, &id, &mine));
            let changes = changes(&found, before.as_ref(), &stored, &read_as);
            if !changes.is_empty()
                && let Err(error) = set(changes)
            {
                shown.problems = found.problems;
                shown.trouble = Some(format!(
                    "What was changed in it could not be stored: {error}. It is tried again."
                ));
                return shown;
            }
        }
        let stored = match self::stored(self.store.as_ref()) {
            Ok(stored) => stored,
            Err(error) => {
                shown.trouble = Some(format!("The store could not be read: {error}."));
                return shown;
            }
        };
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
        form::claim(&mut document, &mine.called, &id);
        let new = match &start {
            Some(_) if document.is_empty() && !is_new => text.clone(),
            Some(_) if document.is_empty() => form::HEADER.to_owned(),
            Some(start) => format!("{start}{document}"),
            None => document.to_string(),
        };
        shown.problems = found.problems;
        let kept = match new == text && place.text.is_some() {
            true => text,
            false => match self.replace(&place, &new) {
                Ok(()) => new,
                // Somebody is writing it: what they wrote is read next.
                Err(Kept::Changed) => return shown,
                Err(why) => {
                    shown.trouble = Some(format!("Pacer cannot write it: {why}."));
                    text
                }
            },
        };
        // Where it is now that it is there: a folder that was made for it, or one that the name
        // only leads to, is named as the next look names it.
        let real = fs::canonicalize(&place.path).unwrap_or(place.path);
        self.remember(Last {
            path: self.here.settings.clone(),
            device: device(&real),
            real: Some(real),
            computer: mine.called,
            text: kept,
        });
        shown
    }

    fn replace(&self, place: &OwnPlace, new: &str) -> Result<(), Kept> {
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

/// What the store says of those that are in the file, by name.
fn stored(store: &dyn Store) -> StoreResult<BTreeMap<String, form::Said>> {
    let all = settings_here(store)?.into_iter();
    let said = all.filter_map(|(name, change)| {
        let value = change.value?;
        form::is_in_file(&name).then(|| (name.key(), form::Said { name, value }))
    });
    Ok(said.collect())
}

/// What the file said the last time. Of a table that is not this computer's now, or was not
/// then, what was in it says nothing about what is in this one's; and where this computer has
/// no table now, as in a file from another computer, nothing of it alone is taken back.
fn before(last: &Last, id: &str, now: &form::Mine) -> BTreeMap<String, form::Said> {
    let was = form::mine(&last.text, id, &last.computer);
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

/// What to store of what is in the file. Only what is different from the last time counts,
/// and only a line taken out of a file that can be read takes a setting back. Without a last
/// time nothing is taken back.
fn changes(
    found: &form::Found,
    before: Option<&BTreeMap<String, form::Said>>,
    stored: &BTreeMap<String, form::Said>,
    read_as: &str,
) -> Vec<(SettingName, Option<Value>)> {
    let mut changes = vec![];
    for (key, said) in &found.values {
        let was = before.and_then(|before| before.get(key));
        let is_new = was.is_none_or(|was| !form::same(&was.value, &said.value));
        let is_other = stored
            .get(key)
            .is_none_or(|now| !form::same(&now.value, &said.value));
        if is_new && is_other {
            changes.push((said.name.clone(), Some(said.value.clone())));
        }
    }
    for (key, was) in before.into_iter().flatten() {
        let place = form::place(&was.name, read_as);
        let is_blocked = place.is_none_or(|place| found.is_blocked(&place));
        if !found.values.contains_key(key) && !is_blocked && stored.contains_key(key) {
            changes.push((was.name.clone(), None));
        }
    }
    changes
}

/// Writes what the store says where the file says something else, as little as can be.
fn write(
    document: &mut DocumentMut,
    found: &form::Found,
    stored: &BTreeMap<String, form::Said>,
    read_as: &str,
    computer: &str,
) {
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
            (None, Some(_)) => form::take(document, &path),
            (None, None) => {}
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
    let id = keeping.store.id().to_string();
    let mine = form::mine(text, &id, &keeping.computer());
    match form::read(text, &mine.name) {
        Ok(found) => shown.problems = found.problems,
        Err(problem) => shown.problems = vec![problem],
    }
    if let Err(why) = place.can_change() {
        shown.trouble = Some(format!("Pacer cannot write it: {why}."));
    }
    shown
}

/// For the daemon, after a switch of reports was changed at its API: what is off in the store
/// is off in the copy beside it before that is answered, whatever the thread that keeps the
/// file is doing. Under the lock, or a look that read the store before the change could turn
/// the copy back on after.
pub fn lower_switches(here: &Locations, store: &dyn Store) {
    let lock = lock(&here.data);
    reports::lower_to_store(here, store);
    drop(lock);
}

/// Brings the switches of reports to what the store says now, after a command changed them.
#[cfg(feature = "online")]
pub fn follow_switches(pacer: &Pacer, here: &Locations) {
    let lock = lock(&here.data);
    let mut nothing = |_: Vec<(SettingName, Option<Value>)>| Ok(());
    reports::follow_store(
        here,
        pacer.store.as_ref(),
        &mut Told::default(),
        &mut nothing,
    );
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
