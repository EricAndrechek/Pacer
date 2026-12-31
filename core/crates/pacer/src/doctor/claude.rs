//! Claude Code's settings, the plugin and the statusline step: both are silent whatever
//! happens, so somebody has to look.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::Duration;

use pacer_platform_native::commands::run_with;
use pacer_platform_native::files::make_folder;
use pacer_source_claude::settings::Plugin;
use pacer_source_claude::{ClientVersion, is_of_desktop};

use super::Check;
use crate::open::{Pacer, desktops, places};
use crate::setup::{Claude, Here, Settings, carried, elsewhere, on_path, own_path};

const ABOUT: &str = "claude";
const PLUGIN: &str = "plugin";
const LINE: &str = "statusline";

const SETUP: &str = "pacer setup";

fn desktop(agents: usize) -> String {
    let many = match agents {
        0 => String::new(),
        1 => ", one of them an agent's".to_owned(),
        agents => format!(", {agents} of them its agents'"),
    };
    format!(
        "Claude Desktop is here too. Its sessions are counted{many}, for the account that it was \
         signed in to."
    )
}

/// Claude Desktop's, if there is one, and what became of the folders that somebody named: that
/// nothing is counted in one of them is seen nowhere else.
fn desktops_here(here: &Here, pacer: Option<&Pacer>, checks: &mut Vec<Check>) {
    let mut places = places(&here.places);
    places.desktops = pacer.map_or_else(Vec::new, |pacer| desktops(pacer.store.as_ref()));
    if let Some(agents) = places.sessions_of_desktop() {
        checks.push(Check::ok(ABOUT, desktop(agents)));
    }
    for folder in &places.desktops {
        let named = format!("`desktop.folders` names {}", here.short(folder));
        checks.push(if is_of_desktop(folder) {
            Check::ok(ABOUT, format!("{named}, which is read too."))
        } else if folder.is_dir() {
            Check::note(
                ABOUT,
                format!("{named}, where Claude Desktop keeps no session."),
            )
        } else {
            Check::note(
                ABOUT,
                format!("{named}, which is not there now. It is read once it is."),
            )
        });
    }
}

pub fn look(here: &Here, claude: &Claude, pacer: Option<&Pacer>, checks: &mut Vec<Check>) {
    let step = claude.has_step();
    match (claude.used.first(), claude.is_old()) {
        (None, _) => checks.push(Check::note(ABOUT, "Claude Code was not used here yet.")),
        (Some(_), None) => {}
        (Some(_), Some(client)) if step => checks.push(Check::ok(
            ABOUT,
            format!("{client} is too old for the plugin, so the statusline step reports."),
        )),
        (Some(_), Some(client)) => checks.push(
            Check::todo(
                ABOUT,
                format!(
                    "{client} is too old for the plugin, which needs {}. Update it and run setup \
                     again, or let the statusline report.",
                    ClientVersion::FIRST_WITH_PLUGINS
                ),
            )
            .run("claude update && pacer setup")
            .run("pacer setup --statusline"),
        ),
    }
    if let (Some(used), None) = (claude.used.first(), claude.is_old()) {
        checks.push(Check::ok(ABOUT, format!("{} was used last.", used.client)));
    }
    desktops_here(here, pacer, checks);
    for settings in &claude.settings {
        checks.push(entries(here, claude, settings));
    }
    obstacles(here, claude, checks);
    for (path, _) in elsewhere(here, claude) {
        checks.push(Check::todo(
            PLUGIN,
            format!(
                "“env” in {} makes it look for Pacer in another folder than this shell does. Set \
                 PACER_DATA_DIR to the same in both.",
                here.short(&path)
            ),
        ));
    }
    let has_any = Plugin::ALL.iter().any(|plugin| claude.has_plugin(*plugin));
    if !has_any && !step {
        return;
    }
    if carried::is_written(&here.data) {
        inbox(here, checks);
    } else {
        checks.push(
            Check::todo(
                PLUGIN,
                "Its files are missing, changed or of another version.",
            )
            .run(SETUP),
        );
    }
    if step {
        checks.push(try_step(here));
    }
    if claude.has_plugin(Plugin::Agents) {
        checks.push(waits(here));
    }
    if claude.has_plugin(Plugin::Agents) && !finds_pacer(here) {
        let check = Check::todo(
            PLUGIN,
            "The one that pauses Claude does not find this program. It looks in PATH, \
             ~/.local/bin, /usr/local/bin and /opt/homebrew/bin.",
        );
        checks.push(match own_path() {
            Ok(own) => check.run(format!(
                "mkdir -p ~/.local/bin && ln -s {} ~/.local/bin/pacer",
                here.short(&own)
            )),
            Err(_) => check,
        });
    }
}

/// How a paused session waits (`core/docs/gate.md`, "A wait with no process"): inside Claude
/// Code where the daemon keeps the file that it waits on, as the daemon says, and else with a
/// `pacer wait` of its own.
fn waits(here: &Here) -> Check {
    let about = pacer_client::any_daemon(&here.data);
    let file = about.and_then(|about| about.room_file);
    match file.filter(|file| Path::new(file).is_file()) {
        Some(_) => Check::ok(
            PLUGIN,
            "A paused session waits inside Claude Code, on the file that the daemon keeps.",
        ),
        None => Check::note(
            PLUGIN,
            "A paused session waits with a `pacer wait` of its own: no daemon keeps the file that \
             it could wait on.",
        ),
    }
}

/// As in `core/plugins/claude-agents/hooks/pacer.js`. Claude Code can have another `PATH`
/// than this shell; nothing here can know it.
fn finds_pacer(here: &Here) -> bool {
    let more = [
        here.places
            .home
            .join("Library/Application Support/Pacer/bin"),
        here.places.home.join(".local/bin"),
        "/usr/local/bin".into(),
        "/opt/homebrew/bin".into(),
    ];
    on_path("pacer").is_some() || more.iter().any(|folder| folder.join("pacer").exists())
}

fn entries(here: &Here, claude: &Claude, settings: &Settings) -> Check {
    let path = here.short(&settings.path);
    let there = match &settings.there {
        Ok(there) => there,
        Err(why) => return Check::todo(PLUGIN, format!("{path} cannot be used: {why}.")),
    };
    let folder = carried::marketplace(&here.data);
    let is_ours = there.folder.as_deref().map(Path::new) == Some(&folder);
    let step = there.step.as_ref();
    let is_our_step = step.is_some_and(|it| Path::new(&it.data) == here.data);
    let is_on = there.plugins.contains(&Plugin::Readings);
    let agents = if there.plugins.contains(&Plugin::Agents) {
        ", and the one that pauses Claude"
    } else {
        ""
    };
    match () {
        () if is_on && is_ours && (step.is_none() || is_our_step) => {
            Check::ok(PLUGIN, format!("{path} turns it on{agents}."))
        }
        () if is_on || step.is_some() && !is_our_step => Check::todo(
            PLUGIN,
            format!(
                "{path} names another folder of Pacer's than {}.",
                here.short(&here.data)
            ),
        )
        .run(SETUP),
        () if there.turned_off.contains(&Plugin::Readings) => Check::note(
            PLUGIN,
            format!(
                "It is turned off in {path}, so Pacer hears nothing of limits. Setup leaves \
                     it so: take out the line to turn it on."
            ),
        ),
        () if is_our_step || claude.is_old().is_some() => {
            Check::note(PLUGIN, format!("{path} does not turn it on."))
        }
        () => Check::todo(
            PLUGIN,
            format!("{path} does not turn it on, so Pacer hears nothing of limits."),
        )
        .run(SETUP),
    }
}

fn obstacles(here: &Here, claude: &Claude, checks: &mut Vec<Check>) {
    for obstacle in &claude.obstacles {
        let file = here.short(&obstacle.file);
        let policy = &obstacle.policy;
        checks.push(match (policy.plugins, policy.statusline) {
            (Some(key), Some(_)) => {
                let text = format!(
                    "“{key}” in {file} keeps every plugin and the statusline from working. Usage \
                     is counted, and limits are not known while that is so."
                );
                if obstacle.managed {
                    Check::note(PLUGIN, text)
                } else {
                    Check::todo(PLUGIN, text)
                }
            }
            (Some(key), None) if claude.has_step() => Check::note(
                PLUGIN,
                format!("“{key}” in {file} keeps it from working. The statusline step reports."),
            ),
            (Some(key), None) => {
                Check::todo(PLUGIN, format!("“{key}” in {file} keeps it from working."))
                    .run("pacer setup --statusline")
            }
            (None, _) if !claude.has_step() => continue,
            (None, _) => Check::note(
                LINE,
                format!("{file} has a statusline of its own, which goes before yours."),
            ),
        });
    }
}

/// Whether the plugin could leave something there.
fn inbox(here: &Here, checks: &mut Vec<Check>) {
    let inbox = here.inbox();
    if !inbox.is_dir() {
        checks.push(Check::todo(PLUGIN, "The folder for what it reports is missing.").run(SETUP));
        return;
    }
    // Names that no reader takes for a message.
    let (one, two) = (inbox.join(".doctor-1"), inbox.join(".doctor-2"));
    let tried = fs::write(&one, "{}")
        .and_then(|()| fs::rename(&one, &two))
        .and_then(|()| fs::remove_file(&two));
    if let Err(error) = tried {
        let _ = fs::remove_file(&one);
        checks.push(Check::todo(
            PLUGIN,
            format!("{} cannot be written: {error}.", here.short(&inbox)),
        ));
    }
}

/// What Claude Code gives to a statusline, as far as the step looks at it.
const MESSAGE: &[u8] = br#"{"session_id":"doctor","rate_limits":{"doctor":{"used_percentage":1}}}"#;

/// Runs it as Claude Code does, with a folder of its own.
fn try_step(here: &Here) -> Check {
    let step = carried::step(&here.data);
    if !step.is_file() {
        return Check::todo(LINE, "The step in front of your statusline is missing.").run(SETUP);
    }
    let folder = here.data.join(".doctor");
    let inbox = folder.join("inbox");
    let words = [folder.as_os_str()];
    let left = make_folder(&inbox)
        .and_then(|()| run_with(step.as_os_str(), &words, MESSAGE, Duration::from_secs(5)))
        .and_then(|_| fs::read_dir(&inbox))
        .map(|files| files.flatten().next());
    let check = match left {
        Err(error) => Check::todo(LINE, format!("The step does not start: {error}.")),
        Ok(None) => Check::todo(LINE, "The step starts and leaves nothing.").run(SETUP),
        Ok(Some(file)) if fs::read(file.path()).is_ok_and(|text| text != MESSAGE) => {
            Check::todo(LINE, "The step does not pass on what it is given.").run(SETUP)
        }
        // By these it knows that it wrote the same before.
        Ok(Some(file)) if file.metadata().is_ok_and(|found| found.mtime_nsec() == 0) => {
            Check::note(
                LINE,
                "The step works. This disk keeps times in whole seconds, so it writes a small file \
             at every redraw.",
            )
        }
        Ok(Some(_)) => Check::ok(LINE, "The step in front of it works."),
    };
    let _ = fs::remove_dir_all(&folder);
    check
}
