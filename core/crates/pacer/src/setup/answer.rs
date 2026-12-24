//! What there is and what would be changed, for a program that asks the person in its own
//! words: the Mac app's screen. `core/docs/setup.md` describes every field.

use std::path::{Path, PathBuf};

use pacer_ports::Clock;
use pacer_source_claude::settings::Plugin;
use serde::Serialize;

use super::claude::{Claude, Need};
use super::options::Options;
use super::plan::Plan;
use super::record::Record;
use super::requests::{Not, Other, Requests};
use super::service::on_path;
use super::{Here, SystemClock, apply, carried, find, note_declined, say};
use crate::open::VERSION;
use crate::{Failure, print};

const SCHEMA_VERSION: u32 = 1;

/// Where the plugin that pauses work looks for `pacer` beside the PATH, which a program that
/// was started from the desktop hardly has.
const ALSO_IN: [&str; 2] = ["/usr/local/bin", "/opt/homebrew/bin"];

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Answer {
    schema_version: u32,
    version: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    claude_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    command: Option<Command>,
    limits: Switch,
    agents: Switch,
    requests: Telling,
    /// Whether a statusline has Pacer's step in front of it.
    statusline_step: bool,
    changes: Vec<Change>,
    by_hand: Vec<ByHand>,
    #[serde(skip_serializing_if = "Option::is_none")]
    own_files: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    done: Option<Done>,
}

/// The first `pacer` there is.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Command {
    path: String,
    is_this: bool,
}

#[derive(Debug, Serialize)]
struct Switch {
    on: bool,
    /// Why it does not work though it is on, or would not.
    #[serde(skip_serializing_if = "Option::is_none")]
    trouble: Option<String>,
}

/// Whether Claude Code tells of each request it makes.
#[derive(Debug, Default, Serialize)]
struct Telling {
    on: bool,
    /// Why it does not, or would not from then on.
    #[serde(skip_serializing_if = "Option::is_none")]
    why: Option<&'static str>,
    /// What somebody else's telemetry is known by, and the file it is in unless that is the
    /// environment of this process.
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    trouble: Option<String>,
}

/// Of one settings file of Claude Code's.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Change {
    path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    link_to: Option<String>,
    adds: Vec<String>,
    removes: Vec<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    in_front: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ByHand {
    path: String,
    why: String,
    adds: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    in_front: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Done {
    is_all: bool,
    failed: Vec<Failed>,
    /// Why what Pacer tells its makers is off on this computer alone, and not in the settings.
    #[serde(skip_serializing_if = "Option::is_none")]
    telemetry: Option<String>,
}

#[derive(Debug, Serialize)]
struct Failed {
    /// `settings`, `service` or `linger`.
    about: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<String>,
    why: String,
}

/// Only looks without `--yes`.
pub fn run(here: &Here, options: Options, record: Option<&Record>) -> Result<u8, Failure> {
    let plan = find(here, options, record);
    if !options.yes {
        return tell(here, &plan, None);
    }
    let done = match plan.is_empty() {
        true => {
            note_declined(here, &plan, record);
            apply::Done::default()
        }
        false => apply::apply(here, &plan, SystemClock.now())?,
    };
    // What is told is how things are now.
    let record = Record::read(&here.data).ok().flatten();
    let now = find(here, options, record.as_ref());
    tell(here, &now, Some(&done))?;
    Ok(match done.silent {
        Some(_) => 1,
        None if done.is_all() && !now.leaves_work() => 0,
        None => 2,
    })
}

fn tell(here: &Here, plan: &Plan, done: Option<&apply::Done>) -> Result<u8, Failure> {
    let answer = answer(here, plan, done);
    let text = serde_json::to_string(&answer);
    // Cannot fail: every field of it is text.
    print(&(text.unwrap_or_default() + "\n"))
}

fn answer(here: &Here, plan: &Plan, done: Option<&apply::Done>) -> Answer {
    let claude = Claude::in_files(here);
    let (mut changes, mut by_hand) = (vec![], vec![]);
    for (path, behind, need) in &plan.settings {
        let path = here.short(path);
        match need {
            Need::Nothing => {}
            Need::Change {
                entries,
                gone,
                in_front,
                ..
            } => changes.push(Change {
                path,
                link_to: behind.as_deref().map(|behind| here.short(behind)),
                adds: entries.clone(),
                removes: gone.clone(),
                in_front: in_front.clone(),
            }),
            Need::ByHand {
                why,
                entries,
                in_front,
            } => by_hand.push(ByHand {
                path,
                why: why.clone(),
                adds: entries.clone(),
                in_front: in_front.clone(),
            }),
        }
    }
    Answer {
        statusline_step: claude.has_step(),
        schema_version: SCHEMA_VERSION,
        version: VERSION,
        claude_code: claude.used.first().map(|used| used.client.to_string()),
        command: command(here),
        limits: Switch {
            on: claude.has_plugin(Plugin::Readings),
            trouble: of_any_plugin(here, plan).or_else(|| of_limits(here, plan)),
        },
        agents: Switch {
            on: claude.has_plugin(Plugin::Agents),
            trouble: match carried::plugin(Plugin::Agents) {
                None => Some("It is not in this build of Pacer.".to_owned()),
                Some(_) => of_any_plugin(here, plan),
            },
        },
        requests: telling(here, plan, &claude),
        changes,
        by_hand,
        own_files: plan.copies.then(|| here.short(&here.data)),
        done: done.map(|done| Done {
            is_all: done.is_all() && !plan.leaves_work(),
            failed: failed(here, done),
            telemetry: done.telemetry.clone(),
        }),
    }
}

fn telling(here: &Here, plan: &Plan, claude: &Claude) -> Telling {
    let trouble = plan.requests_trouble.as_ref();
    let found = Telling {
        on: claude.tells(),
        trouble: trouble.map(|why| format!("Pacer cannot listen for them: {why}.")),
        ..Telling::default()
    };
    let (why, other) = match &plan.requests {
        Requests::Off(Not::Declined) => ("declined", None),
        Requests::Off(Not::Old) => ("old", None),
        Requests::Off(Not::NoService { .. }) => ("no-service", None),
        Requests::Off(Not::Other(Other { name, file })) => ("other", Some((name, file.as_ref()))),
        // Of several folders one can have telemetry of its own.
        Requests::On(..) | Requests::AsIs => match plan.apart.first() {
            Some((path, name)) => ("other", Some((name, Some(path)))),
            None => return found,
        },
    };
    let (name, path) = other.unzip();
    Telling {
        why: Some(why),
        name: name.cloned(),
        path: path.flatten().map(|path| here.short(path)),
        ..found
    }
}

/// What keeps every plugin from working.
fn of_any_plugin(here: &Here, plan: &Plan) -> Option<String> {
    if let Some(client) = plan.old_client {
        return Some(format!(
            "Claude Code {client}, used here last, is too old for it."
        ));
    }
    let obstacle = plan.obstacle.as_ref();
    obstacle.map(|obstacle| say::obstacle_text(here, obstacle))
}

fn of_limits(here: &Here, plan: &Plan) -> Option<String> {
    if let Some(path) = &plan.readings_off_in {
        return Some(format!("It is turned off in {}.", here.short(path)));
    }
    let (path, data) = plan.elsewhere.first()?;
    Some(format!(
        "“env” in {} makes Claude Code look for Pacer in {data}.",
        here.short(path)
    ))
}

fn failed(here: &Here, done: &apply::Done) -> Vec<Failed> {
    let settings = done.settings.iter().map(|(path, kept)| Failed {
        about: "settings",
        path: Some(here.short(path)),
        why: format!("{kept}."),
    });
    let service = done.service.as_ref().map(|why| format!("{why}."));
    let silent = done.silent.as_ref().map(say::silent);
    let more = |about: &'static str| {
        move |why: String| Failed {
            about,
            path: None,
            why,
        }
    };
    let linger = done.linger.as_ref().map(|why| format!("{why}."));
    settings
        .chain(service.or(silent).map(more("service")))
        .chain(linger.map(more("linger")))
        .collect()
}

fn command(here: &Here) -> Option<Command> {
    let more = ALSO_IN.map(PathBuf::from);
    let more = [here.places.home.join(".local/bin")]
        .into_iter()
        .chain(more);
    let mut more = more.map(|folder| folder.join("pacer"));
    let found = on_path("pacer").or_else(|| more.find(|file| file.is_file()))?;
    let is_this = |found: &Path| {
        let running = std::env::current_exe().ok()?.canonicalize().ok()?;
        Some(found.canonicalize().ok()? == running)
    };
    Some(Command {
        is_this: is_this(&found).unwrap_or(false),
        path: here.short(&found),
    })
}
