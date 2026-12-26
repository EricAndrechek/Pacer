//! `pacer setup --remove`: everything back as it was, but for the history.

use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use pacer_daemon::{Intake, ROOM_FILE};
use pacer_platform_native::files::{Kept, OwnPlace};
use pacer_platform_native::services::{self, Manager};
use pacer_source_claude::Places;
use pacer_source_claude::settings::{self, Change};

use super::claude::change;
use super::record::{Record, leave, only_one};
use super::service::{self, Found, LOG_FILE, NAME, Unit, manager, own_path, remove_if_there};
use super::{Here, carried, listed, moment};
use crate::{Failure, prices, reports, settings_file};

/// One settings file with something of Pacer's in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub path: PathBuf,
    pub back: Back,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Back {
    To {
        place: OwnPlace,
        change: Change,
    },
    /// There was none before setup.
    Delete {
        place: OwnPlace,
        folder: bool,
    },
    ByHand {
        why: String,
        /// Something of Pacer's is in it, and not only a file that cannot be read.
        ours: bool,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    pub settings: Vec<Settings>,
    pub unit: Option<Unit>,
    /// The folder that the unit is below was not there before.
    pub made_config: bool,
    pub lingering: bool,
    /// Folders where Claude Code has us in its own lists.
    pub listed: Vec<PathBuf>,
    /// Pacer's own files are there.
    pub copies: bool,
    /// Settings that only the person can change still name Pacer, so all that they need stays:
    /// without the service Claude Code would tell of its requests whoever takes that port next.
    /// And only the unit knows which folder is Pacer's, if the next shell does not.
    pub is_held: bool,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.settings.is_empty()
            && self.unit.is_none()
            && !(self.lingering || self.copies)
            && self.listed.is_empty()
    }

    /// Nothing can be done before the person did their part.
    pub fn is_only_by_hand(&self) -> bool {
        let by_hand = |it: &Settings| matches!(it.back, Back::ByHand { .. });
        self.is_held && self.settings.iter().all(by_hand)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Done {
    pub settings: Vec<(PathBuf, Kept)>,
    pub service: Option<String>,
    pub linger: Option<String>,
    /// Claude Code still lists us there, which does nothing.
    pub listed: Vec<PathBuf>,
    /// Somebody has turned off what Pacer tells its makers, and that stays.
    pub keeps_no: bool,
    /// Where the tokens that Pacer kept are still, and why.
    pub tokens: Option<(String, String)>,
}

impl Done {
    pub fn is_all(&self) -> bool {
        self.settings.is_empty() && self.service.is_none() && self.linger.is_none()
    }
}

pub fn plan(here: &Here, places: &Places, record: Option<&Record>) -> Plan {
    let nothing = Record::default();
    let record_or_none = record.unwrap_or(&nothing);
    // Where they are now, and where they were when setup ran in another shell.
    let mut paths: Vec<(PathBuf, OwnPlace)> = vec![];
    let mut by_hand = vec![];
    let mut listed = BTreeSet::new();
    let now = places.settings().into_iter();
    let now = now.map(|folder| folder.join("settings.json"));
    let then = record_or_none.settings.iter().map(|file| file.path.clone());
    for path in now.chain(then) {
        listed.extend(
            path.parent()
                .filter(|it| listed::is_in(it))
                .map(Path::to_owned),
        );
        match OwnPlace::of(&path) {
            Ok(place) if paths.iter().any(|(_, known)| known.path == place.path) => {}
            Ok(place) => paths.push((path, place)),
            // Nothing can be said to be ours in what cannot be read.
            Err(Kept::DeadLink | Kept::NoFile) => {}
            Err(kept) => by_hand.push(Settings {
                back: Back::ByHand {
                    why: kept.to_string(),
                    ours: record_or_none.settings.iter().any(|file| file.path == path),
                },
                path,
            }),
        }
    }
    let files = paths.into_iter();
    let mut settings: Vec<_> = files
        .filter_map(|(path, place)| {
            let back = back(place, record_or_none)?;
            Some(Settings { path, back })
        })
        .collect();
    settings.append(&mut by_hand);
    let unit = own_path()
        .ok()
        .and_then(|program| Unit::new(&here.places, &program).ok());
    let is_held = |it: &Settings| matches!(it.back, Back::ByHand { ours: true, .. });
    if settings.iter().any(is_held) {
        return Plan {
            settings,
            is_held: true,
            ..Plan::default()
        };
    }
    Plan {
        settings,
        unit: unit.filter(|unit| matches!(unit.find(), Found::Same | Found::Old)),
        made_config: record_or_none.made_config,
        lingering: record_or_none.lingering && services::lingers(),
        listed: listed.into_iter().collect(),
        copies: record.is_some()
            || carried::marketplace(&here.data).is_dir()
            || here.inbox().is_dir(),
        is_held: false,
    }
}

/// What the service has of servers and can have again, and when it asked for it last: the
/// prices without their date would not be asked for anew.
///
/// Not `limits-asked.json`, which belongs to the history that stays. It has who was signed in
/// at the last look: after a later setup, the work of somebody who came meanwhile would be
/// counted as that one's. And it has when each login was asked with. Who sets up twice would
/// ask too often, and be refused for a while.
const FETCHED: [&str; 3] = [prices::FILE, "prices-looked", "prices-trouble.json"];

/// By these it is seen in a file that cannot be read as settings.
const OURS: [&str; 3] = [
    settings::MARKETPLACE,
    "pacer-statusline",
    settings::HEADERS_FILE,
];

fn by_hand(why: String) -> Back {
    Back::ByHand { why, ours: true }
}

/// `None` when nothing of Pacer's is in it.
fn back(place: OwnPlace, record: &Record) -> Option<Back> {
    let text = std::str::from_utf8(place.text.as_deref()?).ok()?;
    let file = record.settings.iter().find(|file| file.path == place.path);
    let made = file.map(|file| &file.changes[..]).unwrap_or_default();
    let change = match settings::take_out(text, made) {
        Ok(change) if change.splices.is_empty() => return None,
        Ok(change) => change,
        // Only if it was ours, or this would be said of every file with a comment.
        Err(_) if !OURS.iter().any(|ours| text.contains(ours)) => return None,
        Err(error) => return Some(by_hand(error.to_string())),
    };
    if let Err(kept) = place.can_change() {
        return Some(by_hand(kept.to_string()));
    }
    let is_blank = matches!(
        change.text.split_whitespace().collect::<String>().as_str(),
        "" | "{}"
    );
    Some(match file {
        Some(file) if file.made_file && is_blank => Back::Delete {
            folder: file.made_folder,
            place,
        },
        _ => Back::To { place, change },
    })
}

pub fn remove(here: &Here, plan: &Plan) -> Result<Done, Failure> {
    let data = &here.data;
    let cannot = |error: std::io::Error| {
        Failure::no_answer(format!(
            "Pacer's own files in {} cannot be removed: {error}.",
            data.display()
        ))
    };
    let only = only_one(data).map_err(cannot)?.ok_or_else(|| {
        Failure::no_answer("Another `pacer setup` is at work. Nothing was changed.")
    })?;
    moment("locked");
    let mut done = Done::default();
    for settings in &plan.settings {
        let changed = match &settings.back {
            Back::To { place, change: new } => change(place, Some(&new.text)),
            Back::Delete { place, folder } => change(place, None).map(|()| {
                if let (true, Some(above)) = (folder, place.path.parent()) {
                    // Claude Code has its own things in it, if it was used since.
                    let _ = fs::remove_dir(above);
                }
            }),
            Back::ByHand { .. } => Ok(()),
        };
        if let Err(kept) = changed {
            done.settings.push((settings.path.clone(), kept));
        }
        moment("settings");
    }
    // As when it is held: what Claude Code's settings still name has to be there.
    if plan.is_held || !done.settings.is_empty() {
        return Ok(done);
    }
    if let Some(unit) = &plan.unit {
        done.service = take_away(here, unit, plan.made_config).err();
        moment("service");
    }
    if plan.lingering {
        done.linger = services::set_linger(false).err();
        moment("linger");
    }
    for folder in &plan.listed {
        // Where the settings still name us, it would change them.
        let ours = |text: String| text.contains(settings::MARKETPLACE);
        let is_named = ours(super::claude::read_if_file(&folder.join("settings.json")));
        if is_named || !listed::take_out(here, folder) {
            done.listed.push(folder.clone());
        }
        moment("listed");
    }
    if done.is_all() {
        // The readings that wait are history too.
        here.take_in_inbox();
        Intake::remove(data).map_err(cannot)?;
        carried::remove(data).map_err(cannot)?;
        // And what setup wrote beside the program, where it is still that. One that cannot be
        // taken is no copy that a session would run without the program.
        if let Some(gate) = carried::gate() {
            let _ = gate.remove();
        }
        moment("copies");
        match fs::remove_dir_all(here.inbox()) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(cannot(error)),
            _ => {}
        }
        // With the service gone, the file of paused sessions would speak for nobody.
        for file in FETCHED.into_iter().chain([LOG_FILE, ROOM_FILE]) {
            remove_if_there(&data.join(file)).map_err(cannot)?;
        }
        done.keeps_no = reports::forget(&here.places).map_err(cannot)?;
        // The tokens go with Pacer. When each was asked with stays, as history does.
        done.tokens = forget_tokens(here);
        settings_file::remove_if_untouched(&here.places);
        // Last: until here, a second try knows what there is to undo.
        Record::remove(data).map_err(cannot)?;
        leave(data, only);
    }
    Ok(done)
}

#[cfg(unix)]
fn forget_tokens(here: &Here) -> Option<(String, String)> {
    let vault = pacer_platform_native::vault::of(&here.places);
    let failed = vault.forget().err()?;
    Some((vault.place(), failed.to_string()))
}

/// Pacer keeps none there yet.
#[cfg(not(unix))]
fn forget_tokens(_: &Here) -> Option<(String, String)> {
    None
}

/// Ends the service, and the folder it is in goes with it if setup made that.
pub fn take_away(here: &Here, unit: &Unit, made_folder: bool) -> Result<(), String> {
    let manager = manager();
    // One of another file is not ours to end, and of ours it then knows nothing.
    if let Manager::Here(user) = &manager
        && user.knows(NAME, &unit.path)?
    {
        user.disable(NAME)?;
    }
    unit.remove()?;
    if let Manager::Here(user) = &manager {
        user.reload()?;
    }
    if made_folder {
        // Somebody else may have something in it by now.
        let _ = fs::remove_dir(service::folder(&here.places));
    }
    Ok(())
}
