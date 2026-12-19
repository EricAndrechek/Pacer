//! What setup finds of Claude Code, and what it would change there. Nothing is changed
//! here but by [`change`], and that only in a file that is still what was shown.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use pacer_platform_native::commands::run;
use pacer_platform_native::files::{Kept, OwnPlace, make_folder};
use pacer_source_claude::settings::{self, Change, InPlace, Plugin, Policy, Sends, Step, Wanted};
use pacer_source_claude::{ClientVersion, Used};

use super::plan::places;
use super::requests::{Apart, Other, Requests};
use super::service::on_path;
use super::{Here, carried, fence};
use crate::Failure;

/// Where an organization's settings are put on a computer, with more in a folder beside
/// them. `docs/research/claude-code-data-sources.md` has both.
const MANAGED: &str = if cfg!(target_os = "macos") {
    "/Library/Application Support/ClaudeCode"
} else {
    "/etc/claude-code"
};
/// For a program that starts quickly, on a machine that is busy.
const PATIENCE: Duration = Duration::from_secs(5);
/// Those that came with the login, in the settings folder.
const REMOTE: &str = "remote-settings.json";

/// One settings file of Claude Code's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// As the person knows it.
    pub path: PathBuf,
    pub place: Result<OwnPlace, Kept>,
    /// What of Pacer's is in it. `Err` says why it cannot be read.
    pub there: Result<InPlace, String>,
}

/// Something that keeps the plugin or the statusline from working.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Obstacle {
    pub file: PathBuf,
    /// An organization's, which the person cannot change.
    pub managed: bool,
    pub policy: Policy,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Claude {
    pub settings: Vec<Settings>,
    pub obstacles: Vec<Obstacle>,
    /// An organization says where telemetry goes, or that there is none.
    pub telemetry: Option<Other>,
    /// The sessions used last. None when Claude Code was never used here.
    pub used: Vec<Used>,
    /// The version that is installed, where that had to be asked.
    pub installed: Option<ClientVersion>,
}

impl Settings {
    fn read(folder: &Path) -> Self {
        let path = folder.join("settings.json");
        let place = OwnPlace::of(&path);
        let there = match &place {
            Err(kept) => Err(kept.to_string()),
            Ok(place) => match text(place) {
                None => Err("it is not text".to_owned()),
                Some(text) => settings::in_place(text).map_err(|error| error.to_string()),
            },
        };
        Self { path, place, there }
    }

    /// Where it really is, if a link leads there.
    pub fn behind_link(&self) -> Option<&Path> {
        let is_link = fs::symlink_metadata(&self.path).is_ok_and(|found| found.is_symlink());
        let place = self.place.as_ref().ok()?;
        is_link.then_some(&place.path)
    }
}

/// What is in a file. A pipe or a device is not read: that would wait for whoever writes.
pub(super) fn read_if_file(path: &Path) -> String {
    let is_file = fs::metadata(path).is_ok_and(|found| found.is_file());
    if is_file {
        fs::read_to_string(path).unwrap_or_default()
    } else {
        String::new()
    }
}

/// `None` when it is no text.
fn text(place: &OwnPlace) -> Option<&str> {
    std::str::from_utf8(place.text.as_deref().unwrap_or_default()).ok()
}

impl Claude {
    pub fn find(here: &Here) -> Self {
        Self::in_files(here).with_installed()
    }

    /// What can be found without starting Claude Code.
    pub fn in_files(here: &Here) -> Self {
        let places = places(here);
        let folders = places.settings();
        let ours = carried::marketplace(&here.data);
        let ours = ours.to_string_lossy();
        let (mut obstacles, mut telemetry) = (vec![], None);
        let mut look = |file: PathBuf, managed: bool| {
            let text = read_if_file(&file);
            if managed && telemetry.is_none() {
                let there = settings::in_place(&text).unwrap_or_default();
                let other = there.sending.other;
                telemetry = other.map(|name| Other {
                    name,
                    file: Some(file.clone()),
                });
            }
            let policy = settings::what_is_off(&text, managed, &ours);
            if policy.is_any() {
                obstacles.push(Obstacle {
                    file,
                    managed,
                    policy,
                });
            }
        };
        look(Path::new(MANAGED).join("managed-settings.json"), true);
        let more = fs::read_dir(Path::new(MANAGED).join("managed-settings.d"));
        // A pipe in there is no setting, and is not waited for.
        for file in more.into_iter().flatten().flatten() {
            look(file.path(), true);
        }
        for folder in &folders {
            look(folder.join(REMOTE), true);
            look(folder.join("settings.json"), false);
        }
        Self {
            settings: folders.iter().map(|it| Settings::read(it)).collect(),
            obstacles,
            telemetry,
            used: places.last_used(),
            installed: None,
        }
    }

    /// A version that was used a month ago says little when it is too old: there may be
    /// a newer one by now that was not used yet.
    fn with_installed(mut self) -> Self {
        if self.is_old().is_some()
            && let Some(claude) = on_path("claude")
        {
            let asked = run(claude.as_os_str(), &["--version".as_ref()], &[], PATIENCE);
            self.installed = asked.ok().and_then(|ended| ended.out.parse().ok());
        }
        self
    }

    /// Too old for the plugins, as far as anyone can tell.
    pub fn is_old(&self) -> Option<ClientVersion> {
        let used = self.used.first().map(|used| used.client);
        let client = used.max(self.installed);
        client.filter(|client| !client.has_plugins())
    }

    pub fn plugins_are_off(&self) -> Option<&Obstacle> {
        let mut all = self.obstacles.iter();
        all.find(|it| it.policy.plugins.is_some())
    }

    pub fn statusline_is_off(&self) -> Option<&Obstacle> {
        let mut all = self.obstacles.iter();
        all.find(|it| it.policy.statusline.is_some())
    }

    fn found(&self) -> impl Iterator<Item = &InPlace> {
        self.settings.iter().filter_map(|it| it.there.as_ref().ok())
    }

    /// Whether it is set up to tell Pacer of its requests.
    pub fn tells(&self) -> bool {
        self.found().any(|there| there.sending.to.is_some())
    }

    pub fn has_step(&self) -> bool {
        self.found().any(|there| there.step.is_some())
    }

    /// Where the person turned the plugin off themselves, which is theirs to turn on again.
    pub fn turned_off_in(&self, plugin: Plugin) -> Option<&Path> {
        let off = |found: &&Settings| {
            let there = found.there.as_ref();
            there.is_ok_and(|there| there.turned_off.contains(&plugin))
        };
        self.settings
            .iter()
            .find(off)
            .map(|found| found.path.as_path())
    }

    pub fn has_plugin(&self, plugin: Plugin) -> bool {
        self.found().any(|there| there.plugins.contains(&plugin))
    }
}

/// What one settings file needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Need {
    Nothing,
    Change {
        place: OwnPlace,
        change: Change,
        /// What comes into it, each entry as JSON.
        entries: Vec<String>,
        /// The variables that go.
        gone: Vec<&'static str>,
        /// What goes in front of the person's statusline.
        in_front: Option<String>,
    },
    /// It is left alone, and the person can do it.
    ByHand {
        why: String,
        /// All that is to be in it, as JSON.
        entries: String,
        in_front: Option<String>,
    },
}

/// Why this one's variables stay as they are, though others' may not.
pub fn apart(found: &Settings, requests: &Requests, is_asked: bool) -> Option<Apart> {
    let there = found.there.as_ref().ok()?;
    if !matches!(requests, Requests::On(_)) || there.sending.to.is_some() {
        return None;
    }
    if there.sending.is_somebody_elses() {
        return there.sending.other.clone().map(Apart::Other);
    }
    (!is_asked && found.behind_link().is_some()).then_some(Apart::Link)
}

/// What is wanted of every settings file: what was asked for, and that what is there
/// already fits this data folder.
pub fn need(
    found: &Settings,
    (on, off): (&[Plugin], &[Plugin]),
    step: bool,
    sends: Sends<'_>,
    data: &Path,
) -> Need {
    let nothing = InPlace::default();
    let there = found.there.as_ref().unwrap_or(&nothing);
    let mut plugins = on.to_vec();
    plugins.extend(there.plugins.iter().filter(|plugin| !off.contains(plugin)));
    plugins.sort_unstable();
    plugins.dedup();
    let wanted = Wanted {
        plugins,
        off: off.to_vec(),
        folder: shown(&carried::marketplace(data)),
        step: (step || there.step.is_some()).then(|| Step {
            program: shown(&carried::step(data)),
            data: shown(data),
        }),
        sends,
    };
    let in_front = |there: &InPlace| {
        let step = wanted.step.as_ref()?;
        let own = there.own_line.as_ref()?;
        (there.step.as_ref() != Some(step)).then(|| step.before(own))
    };
    let by_hand = |why: String| {
        // Without what Claude Code is to send: that has a token in it, which is for no
        // screen. All else works without it.
        let mut entries = Wanted {
            sends: Sends::AsIs,
            ..wanted.clone()
        };
        let in_front = in_front(there);
        if in_front.is_some() {
            entries.step = None;
        }
        let entries = settings::add("{}", &entries).unwrap_or_default().text;
        Need::ByHand {
            why,
            entries,
            in_front,
        }
    };
    let place = match &found.place {
        Ok(place) => place,
        Err(kept) => return by_hand(kept.to_string()),
    };
    let Some(text) = text(place) else {
        return by_hand("it is not text".to_owned());
    };
    let change = match settings::add(text, &wanted) {
        Ok(change) => change,
        Err(error) => return by_hand(error.to_string()),
    };
    if change.splices.is_empty() {
        return Need::Nothing;
    }
    if let Err(kept) = place.can_change() {
        return by_hand(kept.to_string());
    }
    Need::Change {
        place: place.clone(),
        entries: wanted.entries(there),
        gone: wanted.taken_out(there),
        in_front: in_front(there),
        change,
    }
}

/// A path as text. The data folder is checked to be text before anything else.
fn shown(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Puts the new text into the file, if it is still what it was, and makes its folder if
/// there is none. It has `mode` afterwards. The only place in Pacer that writes to Claude
/// Code's settings.
pub fn change(place: &OwnPlace, new: Option<&str>, mode: u32) -> Result<(), Kept> {
    fence::check(&place.path).map_err(|_: Failure| Kept::ReadOnly)?;
    if let (Some(folder), Some(_)) = (place.path.parent(), new) {
        make_folder(folder)?;
    }
    let place = OwnPlace {
        mode,
        ..place.clone()
    };
    place.replace(new.map(str::as_bytes))
}
