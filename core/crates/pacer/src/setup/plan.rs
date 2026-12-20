//! What there is to do. Looks at everything and changes nothing.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use pacer_daemon::Intake;
use pacer_domain::UtcMs;
use pacer_platform_native::files::Kept;
use pacer_platform_native::services::{self, Manager};
use pacer_source_claude::settings::{Plugin, Sends};
use pacer_source_claude::{ClientVersion, Places, Used};

use super::claude::{Claude, Need, Obstacle, apart, need};
use super::environment::value_in;
use super::options::Options;
use super::record::{Copies, Record};
use super::requests::{self, Listener, Requests};
use super::service::{
    Found, NAME, Unit, is_in_app, is_kept_by_app, manager, other_on_path, own_path, passed_on,
    written,
};
use super::{Differs, Heard, Here, carried};
use crate::reports;

/// Why the statusline step is wanted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Why {
    Asked,
    /// This Claude Code cannot have the plugin.
    Old(ClientVersion),
    /// Some settings keep plugins from working.
    Forbidden(Obstacle),
    /// The plugin is on, Claude Code answered, and no limits came.
    Silent,
}

/// What is to be done about the service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Service {
    /// Not asked for, or nothing here could run it, which is as good.
    None,
    /// The Mac app has one, be this program in it or not.
    OfTheApp,
    /// It has, and so the one of an earlier setup is started for nothing. It goes.
    InVain(Unit),
    Fine,
    /// Its file is to be written and it is to be started.
    Add(Unit),
    /// The same, in the place of an older one of ours.
    Renew(Unit),
    /// Its file is right, and it does not run or would not start by itself.
    Start(Unit),
    /// Somebody else's file is there.
    NotOurs(PathBuf),
    ByHand(Unit, Kept),
    Impossible(String),
}

impl Service {
    fn is_to_do(&self) -> bool {
        self.is_to_run() || matches!(self, Self::InVain(_))
    }

    pub fn is_to_run(&self) -> bool {
        matches!(self, Self::Add(_) | Self::Renew(_) | Self::Start(_))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// Pacer's own files are missing, or of another version.
    pub copies: bool,
    /// As the person knows them.
    pub settings: Vec<(PathBuf, Option<PathBuf>, Need)>,
    /// Whether Claude Code is to tell of its requests.
    pub requests: Requests,
    /// And where Pacer cannot listen at all, why.
    pub requests_trouble: Option<String>,
    /// Those that stay out of it, and what is set there for something else.
    pub apart: Vec<(PathBuf, String)>,
    /// What to remember of it.
    pub requests_declined: bool,
    /// Where Pacer listened has to go, or was not said yet.
    pub intake: bool,
    pub step: Option<Why>,
    /// It was asked for or would help, and this build does not have it.
    pub step_missing: bool,
    pub agents_missing: bool,
    /// What to remember of whether the plugin that hears the limits is wanted.
    pub limits_declined: bool,
    /// The person turned that one off in the settings, and setup leaves it so.
    pub readings_off_in: Option<PathBuf>,
    /// The plugin that pauses work is off, would work, and nobody said no to it.
    pub can_offer_agents: bool,
    /// The plugin was left out for this.
    pub old_client: Option<ClientVersion>,
    /// And there is no statusline step in its place.
    pub tells_nothing: bool,
    /// It is on, and does nothing while this is so.
    pub obstacle: Option<Obstacle>,
    /// The plugin hears less than it could ([`say::ANSWERS_ARE_KEPT`](super::say)).
    pub answers_are_kept: bool,
    /// Settings that make Claude Code look for Pacer somewhere else.
    pub elsewhere: Vec<(PathBuf, String)>,
    pub service: Service,
    /// This variable says that Pacer's makers are to be told nothing, and the switches that
    /// hold for everything do not say so yet.
    pub telemetry_off: Option<&'static str>,
    /// Variables that this shell does not have, and the service has from last time.
    pub kept: Vec<&'static str>,
    /// The service reads another Claude Code than this shell does, and so does setup where
    /// the shell names none.
    pub differs: Option<Differs>,
    /// What would start it runs, and has nothing running for this person yet.
    pub not_logged_in: bool,
    pub linger: bool,
    /// Whether Pacer is to say anything by itself from now on.
    pub alerts: Option<bool>,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        let is_change = |need: &Need| matches!(need, Need::Change { .. });
        let is_more = self.copies || self.linger || self.intake || self.telemetry_off.is_some();
        !(is_more || self.service.is_to_do())
            && !self.settings.iter().any(|(_, _, need)| is_change(need))
    }

    /// Somebody asked for them by name, and nobody would listen.
    fn are_asked_for_in_vain(&self) -> bool {
        let not = requests::Not::NoService {
            are_asked_for: true,
        };
        self.requests == Requests::Off(not)
    }

    /// Something that only the person can do.
    pub fn leaves_work(&self) -> bool {
        let by_hand = |need: &Need| matches!(need, Need::ByHand { .. });
        self.settings.iter().any(|(_, _, need)| by_hand(need))
            || matches!(
                self.service,
                Service::ByHand(..) | Service::NotOurs(_) | Service::Impossible(_)
            )
            || self.tells_nothing
            || self.agents_missing
            || self.are_asked_for_in_vain()
            || self.step_missing && self.step == Some(Why::Asked)
    }
}

pub fn make(
    here: &Here,
    options: Options,
    claude: &Claude,
    record: Option<&Record>,
    now: UtcMs,
    heard: impl FnOnce() -> Option<Heard>,
) -> Plan {
    let record_or_none = record.cloned().unwrap_or_default();
    let is_on = claude.has_plugin(Plugin::Readings);
    let heard = is_on.then(heard).flatten();
    let old_client = claude.is_old();
    let mut plugins = vec![];
    // What a person wrote in their own settings is not setup's to change, `--yes` or not.
    let limits_declined = options
        .limits
        .map_or(record_or_none.limits_declined, |it| !it);
    let turned_off = claude.turned_off_in(Plugin::Readings);
    // Unless they say now that they want it.
    let turned_off = turned_off.filter(|_| options.limits.is_none() && !limits_declined);
    let readings_off_in = turned_off.map(Path::to_owned);
    if old_client.is_none() && readings_off_in.is_none() && !limits_declined {
        plugins.push(Plugin::Readings);
    }
    let agents = options.agents == Some(true);
    let agents_missing = agents && carried::plugin(Plugin::Agents).is_none();
    if agents && old_client.is_none() && !agents_missing {
        plugins.push(Plugin::Agents);
    }
    let off = [
        (Plugin::Agents, options.agents == Some(false)),
        (Plugin::Readings, limits_declined),
    ];
    let off: Vec<_> = off.iter().filter(|it| it.1).map(|it| it.0).collect();
    let mut step = why_step(options, claude, &record_or_none, now, heard);
    if limits_declined && step != Some(Why::Asked) {
        step = None;
    }
    let step_missing = step.is_some() && carried::STEP.is_none();
    let manager = manager();
    let service = service(here, options, &manager);
    let has_service = service.is_to_run() || service == Service::Fine;
    let listener = match &service {
        _ if has_service || super::is_test("PACER_TEST_LISTENER") => Listener::Runs,
        Service::OfTheApp => Listener::Unknown,
        // Somebody looks after it themselves, or setup was told not to.
        _ if manager != Manager::None && has_unit(here) => Listener::Unknown,
        _ => Listener::None,
    };
    let decided = requests::decide(here, options, claude, &record_or_none, listener);
    let (requests, requests_trouble) = match decided {
        Ok(requests) => (requests, None),
        Err(error) => (Requests::AsIs, Some(error.to_string())),
    };
    let (mut stays, mut is_somewhere) = (vec![], false);
    let settings = claude.settings.iter().map(|found| {
        let step = step.is_some() && !step_missing;
        let mut sends = requests.sends();
        if let Some(other) = apart(found, &requests) {
            stays.push((found.path.clone(), other));
            sends = Sends::Nowhere;
        } else if found.there.is_err() {
            // Something else could be set up there for all that can be seen.
            sends = Sends::AsIs;
        }
        is_somewhere |= matches!(sends, Sends::To(_));
        let need = need(found, (&plugins, &off), step, sends, &here.data);
        let behind = found.behind_link().map(Path::to_owned);
        (found.path.clone(), behind, need)
    });
    let settings: Vec<_> = settings.collect();
    let tells_nothing = old_client.is_some()
        && !limits_declined
        && !claude.has_step()
        && (step.is_none() || step_missing);
    if claude.has_step() && step != Some(Why::Asked) {
        step = None;
    }
    let saved = Intake::read(&here.data);
    let intake = match &requests {
        Requests::On(wanted, _) => {
            is_somewhere && !matches!(&saved, Ok(Some(saved)) if *saved == **wanted)
        }
        Requests::Off(_) => !matches!(saved, Ok(None)),
        Requests::AsIs => false,
    };
    Plan {
        copies: record_or_none.copies != Copies::of_this_program()
            || !carried::is_written(&here.data)
            || !here.inbox().is_dir(),
        settings,
        requests,
        requests_trouble,
        apart: stays,
        requests_declined: match options.background_requests {
            Some(wanted) => !wanted,
            None => record_or_none.requests_declined,
        },
        intake,
        step,
        step_missing,
        agents_missing,
        limits_declined,
        readings_off_in,
        can_offer_agents: options.agents.is_none()
            && !record_or_none.agents_declined
            && old_client.is_none()
            && claude.plugins_are_off().is_none()
            && carried::plugin(Plugin::Agents).is_some()
            && !claude.has_plugin(Plugin::Agents)
            // It asks the first `pacer` it finds. The Mac app's has a plugin of its own for this.
            && other_on_path().is_none(),
        obstacle: claude.plugins_are_off().cloned(),
        old_client,
        tells_nothing,
        alerts: options.alerts,
        answers_are_kept: heard.is_some_and(|heard| heard.answers_are_kept),
        elsewhere: elsewhere(here, claude),
        telemetry_off: asked_not_to_tell(here).filter(|_| reports::has_switch_on(&here.places)),
        kept: passed_on(&here.places).map_or_else(|_| vec![], |it| it.kept),
        differs: Differs::claude().filter(|differs| !differs.is_named_here()),
        not_logged_in: has_service && manager == Manager::NotForThisUser,
        linger: has_service
            && !options.no_linger
            && !super::is_in_windows()
            && !services::lingers()
            && !services::has_screen(),
        service,
    }
}

/// The variable for it, of this shell or of the service that an earlier Pacer set up.
fn asked_not_to_tell(here: &Here) -> Option<&'static str> {
    let unit = written(&here.places).unwrap_or_default();
    reports::off_by(|name| {
        let of_service = || value_in(&unit, name).map(OsString::from);
        std::env::var_os(name).or_else(of_service)
    })
}

fn why_step(
    options: Options,
    claude: &Claude,
    record: &Record,
    now: UtcMs,
    heard: Option<Heard>,
) -> Option<Why> {
    match options.statusline {
        Some(true) => return Some(Why::Asked),
        Some(false) => return None,
        None => {}
    }
    // Offered once, where it can work, and only for use that was seen.
    if record.step_declined
        || claude.has_step()
        || claude.statusline_is_off().is_some()
        || claude.used.is_empty()
    {
        return None;
    }
    if let Some(client) = claude.is_old() {
        return Some(Why::Old(client));
    }
    if let Some(obstacle) = claude.plugins_are_off() {
        return Some(Why::Forbidden(obstacle.clone()));
    }
    let since = UtcMs(record.readings_since?);
    let is_on = claude.has_plugin(Plugin::Readings);
    (is_on && is_silent(&claude.used, since, heard, now)).then_some(Why::Silent)
}

/// Passing a reading on takes a moment, and one that says the same as the last is
/// stored every five minutes only.
const SOON_MS: i64 = 2 * 60_000;
const AGAIN_MS: i64 = 10 * 60_000;

/// Whether a session that began with the plugin on had answers, and nothing came of them.
pub fn is_silent(used: &[Used], since: UtcMs, heard: Option<Heard>, now: UtcMs) -> bool {
    let mut with_plugin = used.iter().filter(|it| it.began > since);
    with_plugin.any(|it| {
        it.at.0 + SOON_MS < now.0 && heard.is_none_or(|heard| heard.at.0 + AGAIN_MS < it.at.0)
    })
}

/// Settings can set the variables that say where Pacer's data is, for Claude Code and
/// so for the plugin.
pub fn elsewhere(here: &Here, claude: &Claude) -> Vec<(PathBuf, String)> {
    let mut found = vec![];
    for settings in &claude.settings {
        let Ok(there) = &settings.there else { continue };
        let home = there.data_home.as_deref();
        let data = match (there.data_dir.as_deref(), home) {
            (Some(data), _) if !data.is_empty() => PathBuf::from(data),
            (_, Some(home)) if !home.is_empty() => Path::new(home).join("pacer"),
            _ => continue,
        };
        if data != here.data {
            found.push((settings.path.clone(), data.display().to_string()));
        }
    }
    found
}

/// Whether there is a service of this name, whoever made it.
fn has_unit(here: &Here) -> bool {
    let unit = own_path().ok();
    let unit = unit.and_then(|program| Unit::new(&here.places, &program).ok());
    unit.is_some_and(|unit| !matches!(unit.find(), Found::Missing))
}

fn service(here: &Here, options: Options, manager: &Manager) -> Service {
    if options.no_service {
        return Service::None;
    }
    if is_in_app() {
        return Service::OfTheApp;
    }
    if *manager == Manager::None {
        return Service::None;
    }
    let program = own_path().map_err(|error| error.to_string());
    let unit = match program.and_then(|program| Unit::new(&here.places, &program)) {
        Ok(unit) => unit,
        Err(why) => return Service::Impossible(why),
    };
    let found = unit.find();
    let can_change = unit.can_change();
    if is_kept_by_app(&here.data, manager) {
        return match (found, can_change) {
            (Found::Same | Found::Old, Ok(())) => Service::InVain(unit),
            _ => Service::OfTheApp,
        };
    }
    match (found, can_change) {
        (Found::Same, _) => {
            let runs = match manager {
                Manager::Here(user) => user.service(NAME).is_ok_and(|service| {
                    service.is_running && service.is_enabled && !service.needs_reload
                }),
                _ => unit.is_linked(),
            };
            if runs {
                Service::Fine
            } else {
                Service::Start(unit)
            }
        }
        (Found::NotOurs, _) => Service::NotOurs(unit.path),
        (Found::Unusable(kept), _) | (_, Err(kept)) => Service::ByHand(unit, kept),
        (Found::Missing, Ok(())) => Service::Add(unit),
        (Found::Old, Ok(())) => Service::Renew(unit),
    }
}

/// Claude Code's folders, as every command of Pacer's has them.
pub fn places(here: &Here) -> Places {
    crate::open::places(&here.places)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn used(began: i64, at: i64) -> Used {
        Used {
            client: ClientVersion::FIRST_WITH_PLUGINS,
            at: UtcMs(at * 60_000),
            began: UtcMs(began * 60_000),
        }
    }

    #[test]
    fn silence_is_an_answer_with_the_plugin_on_and_nothing_heard() {
        let minute = |minute: i64| UtcMs(minute * 60_000);
        let silent = |used: &[Used], heard: Option<i64>| {
            let heard = heard.map(|at| Heard {
                at: minute(at),
                answers_are_kept: true,
            });
            is_silent(used, minute(100), heard, minute(200))
        };
        assert!(silent(&[used(110, 120)], None));
        assert!(silent(&[used(110, 120)], Some(90)));
        assert!(!silent(&[used(110, 120)], Some(115)));
        // Began before the plugin was on, or is answering right now.
        assert!(!silent(&[used(90, 150)], None));
        assert!(!silent(&[used(110, 199)], None));
        assert!(!silent(&[], None));
        assert!(silent(&[used(90, 199), used(110, 120)], None));
    }
}
