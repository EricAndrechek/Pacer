//! Keeps the settings file of `core/docs/settings.md` and the store saying the same: what
//! somebody changes in either is in the other soon after. What the file looks like, and how
//! the two are compared, is for whoever gives the [`SettingsFile`]; here is only when.

use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use pacer_api::{Changed, SettingsFile as FileState};
use pacer_domain::UtcMs;
use pacer_domain::settings::SettingName;
use pacer_ports::{Revision, StoreResult, WatchGuard, Watcher};
use serde_json::Value;

use crate::hub::Hub;

/// Looked at this often whatever happens: a watcher is a hint, and nothing tells of a drive
/// that comes back, or of a link that leads elsewhere now.
const EVERY: Duration = Duration::from_secs(60);

/// What is written to the file in parts is read once it has stayed the same for this long.
const SETTLED: Duration = Duration::from_secs(1);

/// What sets what somebody changed in the file.
pub type Set<'a> = &'a mut dyn FnMut(Vec<(SettingName, Option<Value>)>) -> StoreResult<()>;

/// The file, as whoever knows its form has it.
pub trait SettingsFile: Send {
    /// The folders where a change can be one of the file, its own and that of where a link
    /// leads, of those that are there and small enough to be watched.
    fn folders(&self) -> Vec<PathBuf>;

    /// The names that a change of the file has in them: what else changes there is nothing.
    fn names(&self) -> Vec<OsString>;

    /// One look at the file and the store. `said`: the store's settings may have changed
    /// since the last one. Takes in what changed in the file, with `set`, writes the file if
    /// the store has something else, and says how it stands. `None` where there is no file to
    /// keep, as when nobody knows where it would be.
    fn look(&mut self, said: bool, set: Set<'_>) -> Option<FileState>;
}

/// Looks now, and again whenever a setting changed, something changed in the file's folder,
/// or [`EVERY`] passed, on a thread of its own for as long as the process runs.
pub fn keep_settings_file(
    file: Box<dyn SettingsFile>,
    watcher: Arc<dyn Watcher>,
    hub: &Arc<Hub>,
) -> io::Result<()> {
    let hub = Arc::clone(hub);
    let thread = thread::Builder::new().name("settings file".to_owned());
    thread.spawn(move || Keeper::new(file, watcher, hub).keep())?;
    Ok(())
}

struct Keeper {
    file: Box<dyn SettingsFile>,
    watcher: Arc<dyn Watcher>,
    hub: Arc<Hub>,
    /// What is watched, and until when.
    watching: Option<(Vec<PathBuf>, WatchGuard)>,
}

impl Keeper {
    fn new(file: Box<dyn SettingsFile>, watcher: Arc<dyn Watcher>, hub: Arc<Hub>) -> Self {
        Self {
            file,
            watcher,
            hub,
            watching: None,
        }
    }

    fn keep(mut self) {
        let hub = Arc::clone(&self.hub);
        let mut seen: Option<Revision> = None;
        let mut touched = None;
        let mut looked: Option<UtcMs> = None;
        while !hub.bell.is_stopping() {
            // Before looking: what comes while it looks is for the next time.
            let times = hub.times();
            let changes = hub.changes_since(seen);
            let said = seen.is_none() || changes.topics.contains(&Changed::Settings);
            let is_touched = touched != Some(times.touched);
            let now = hub.clock().now();
            let is_due = looked.is_none_or(|last| left(last, now).is_zero());
            if said || is_touched || is_due {
                if is_touched && touched.is_some() {
                    self.settle();
                }
                touched = Some(hub.times().touched);
                let state = self
                    .file
                    .look(said, &mut |changes| hub.change_settings(changes));
                hub.settings_file_is(state);
                looked = Some(hub.clock().now());
                self.watch();
            }
            seen = Some(Revision(changes.revision));
            let most = left(looked.unwrap_or(now), hub.clock().now());
            let touched = touched.unwrap_or_default();
            hub.wait_while(most, |now| now.news == times.news && now.touched == touched);
        }
    }

    /// Until nothing more is written there for a moment.
    fn settle(&self) {
        loop {
            let before = self.hub.times().touched;
            self.hub.bell.pause(SETTLED);
            if self.hub.times().touched == before || self.hub.bell.is_stopping() {
                return;
            }
        }
    }

    /// Where the file is now, which may be elsewhere than before. What is not watched the
    /// slow look finds.
    fn watch(&mut self) {
        let folders = self.file.folders();
        if self
            .watching
            .as_ref()
            .is_some_and(|(was, _)| *was == folders)
        {
            return;
        }
        self.watching = None;
        if folders.is_empty() {
            return;
        }
        let (hub, names) = (Arc::clone(&self.hub), self.file.names());
        let touched = Box::new(move |changed: Result<&[PathBuf], _>| {
            let is_it = |path: &PathBuf| {
                let name = path.file_name();
                name.is_some_and(|it| names.iter().any(|name| name.as_os_str() == it))
            };
            // What cannot be heard any more may have been it.
            if changed.is_err() || changed.is_ok_and(|paths| paths.iter().any(is_it)) {
                hub.settings_file_touched();
            }
        });
        if let Ok(guard) = self.watcher.watch(&folders, touched) {
            self.watching = Some((folders, guard));
        }
    }
}

/// Until the next look after the one at `last`. A clock that was put back leaves none.
fn left(last: UtcMs, now: UtcMs) -> Duration {
    match u64::try_from(now.0 - last.0) {
        Ok(passed) => EVERY.saturating_sub(Duration::from_millis(passed)),
        Err(_) => Duration::ZERO,
    }
}
