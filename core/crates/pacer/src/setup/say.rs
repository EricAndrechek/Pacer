//! What setup says: what it would do, what it did, and what is left to the person.

use std::path::Path;

use pacer_source_claude::ClientVersion;
use pacer_source_claude::settings::Plugin;

use super::claude::{Need, Obstacle};
use super::plan::{Plan, Service, Why};
use super::remove::{self, Back};
use super::service::NAME;
use super::{Here, apply, listed};
use crate::open::Pacer;
use crate::update::once_a_daemon_runs;

/// What Pacer sends anywhere, for the person to know before they say yes. Nothing today.
///
/// Crash reports and usage data will be on by default on Linux too, and setup says so
/// (decided; `docs/core-design.md`, "Telemetry"). This is the place, and #696 the work
/// that makes it true: until then there is nothing to say.
const SENDS: Option<&str> = None;

/// Why a limit is missing, and which. The statusline has no more to tell.
pub const ANSWERS_ARE_KEPT: [&str; 3] = [
    "Claude Code keeps Claude's answers from plugins here, as it does for an",
    "organization's login or settings. So Pacer knows the limits of five hours and of a",
    "week, and not a model's own.",
];

/// Text that grows by paragraphs.
#[derive(Default)]
pub struct Text(String);

impl Text {
    /// Lines that belong together, after an empty one.
    fn part(&mut self, lines: impl IntoIterator<Item = impl AsRef<str>>) {
        if !self.0.is_empty() {
            self.0.push('\n');
        }
        for line in lines {
            self.0.push_str(line.as_ref());
            self.0.push('\n');
        }
    }

    pub fn done(self) -> String {
        self.0
    }
}

/// `will_ask` about the plugin that pauses work, so it is not mentioned yet.
pub fn plan(here: &Here, plan: &Plan, will_ask: bool) -> Text {
    let mut text = Text::default();
    text.part(["Pacer would do this:"]);
    for (path, behind, need) in &plan.settings {
        if let Need::Change {
            entries, in_front, ..
        } = need
        {
            text.part(settings(
                here,
                plan,
                (path, behind.as_deref()),
                entries,
                in_front.as_deref(),
            ));
        }
    }
    match &plan.service {
        Service::Add(unit) => {
            let mut lines = vec![
                format!("  Add a background service, {}", here.short(&unit.path)),
                "    It takes in what is new as you work. Commands like `pacer usage` do that too,"
                    .into(),
                "    so they are right without it, and quicker with it.".into(),
            ];
            lines.extend(once_a_daemon_runs().map(|updates| format!("    {updates}")));
            text.part(lines);
        }
        Service::Renew(unit) => text.part([
            &format!("  Renew the background service, {}", here.short(&unit.path)),
            "    It was set up for another place or by another version.",
        ]),
        Service::Start(_) => text.part([&format!(
            "  Start the background service, {NAME}, now and at every login"
        )]),
        _ => {}
    }
    if plan.linger {
        text.part([
            "  Let your services run while you are logged out (loginctl enable-linger)",
            "    Otherwise the background service ends with your last session here.",
        ]);
    }
    if plan.copies {
        text.part([format!(
            "  Write Pacer's own files to {}",
            here.short(&here.data)
        )]);
    }
    notes(here, plan, &mut text);
    if plan.can_offer_agents && !will_ask {
        text.part([
            "Not turned on: a second plugin, which pauses Claude before a limit and starts it",
            "again when there is room. `pacer setup --agents` turns it on.",
        ]);
    }
    if let Some(sends) = SENDS {
        text.part([sends]);
    }
    text.part(["`pacer setup --remove` puts all of it back."]);
    text
}

/// Whether these entries turn it on.
fn turns_on(entries: &str, plugin: Plugin) -> bool {
    entries.contains(&format!("\"{}\": true", plugin.key()))
}

fn settings(
    here: &Here,
    plan: &Plan,
    (path, behind): (&Path, Option<&Path>),
    entries: &[String],
    in_front: Option<&str>,
) -> Vec<String> {
    let mut lines = vec![format!(
        "  Change Claude Code's settings, {}",
        here.short(path)
    )];
    if let Some(behind) = behind {
        lines.push(format!("  (a link to {}, which stays)", here.short(behind)));
    }
    lines.extend(entries.iter().map(|entry| format!("    + {entry}")));
    if entries.iter().any(|it| turns_on(it, Plugin::Readings)) {
        lines.push(
            "    A plugin that tells Pacer, on this computer, how much of your limits is".into(),
        );
        lines.push("    used. Claude does not see it.".into());
    }
    if entries.iter().any(|it| turns_on(it, Plugin::Agents)) {
        lines.push(
            "    A plugin that pauses Claude before a limit: it tells the agent to commit and"
                .into(),
        );
        lines.push("    stop, and starts it again when there is room.".into());
    }
    if let Some(in_front) = in_front {
        lines
            .push("    + in front of the command of your statusline, which stays as it is:".into());
        lines.push(format!("      {}", in_front.trim_end()));
    }
    if in_front.is_some() || entries.iter().any(|it| it.contains("pacer-statusline")) {
        lines.extend(why(here, plan.step.as_ref()));
    }
    lines.push("    Everything else in the file stays as it is.".into());
    lines
}

fn why(here: &Here, why: Option<&Why>) -> Vec<String> {
    let line = match why {
        None => return vec![],
        Some(Why::Asked) => {
            return vec![
                "    A small program that passes on what Claude Code gives to the statusline about"
                    .into(),
                "    your limits. It shows nothing itself.".into(),
            ];
        }
        Some(Why::Old(client)) => {
            format!("    Claude Code {client}, used here last, is too old for Pacer's plugin.")
        }
        Some(Why::Forbidden(obstacle)) => format!("    {}", obstacle_text(here, obstacle)),
        Some(Why::Silent) => {
            "    Claude Code answered here, and the plugin told Pacer nothing of it.".into()
        }
    };
    vec![
        line,
        "    This small program passes on what Claude Code gives to the statusline about your"
            .into(),
        "    limits, and shows nothing itself. To leave it out: `pacer setup --no-statusline`."
            .into(),
    ]
}

fn obstacle_text(here: &Here, obstacle: &Obstacle) -> String {
    let key = obstacle.policy.plugins.or(obstacle.policy.statusline);
    format!(
        "“{}” in {} keeps plugins from working.",
        key.unwrap_or_default(),
        here.short(&obstacle.file)
    )
}

/// What the person should know, whether something is to be done or not.
fn notes(here: &Here, plan: &Plan, text: &mut Text) {
    for (path, behind, need) in &plan.settings {
        let Need::ByHand {
            why,
            entries,
            in_front,
        } = need
        else {
            continue;
        };
        let mut lines = vec![format!("{} stays as it is: {why}.", here.short(path))];
        if let Some(behind) = behind {
            lines.push(format!("(It is a link to {}.)", behind.display()));
        }
        lines.push("Add this to it yourself, or wherever it is made:".into());
        lines.extend(entries.lines().map(|line| format!("  {line}")));
        if let Some(in_front) = in_front {
            lines.push("and this in front of the command of your statusline:".into());
            lines.push(format!("  {}", in_front.trim_end()));
        }
        text.part(lines);
    }
    if let Some(client) = plan.old_client {
        let first = ClientVersion::FIRST_WITH_PLUGINS;
        let mut lines = vec![];
        if !matches!(plan.step, Some(Why::Old(_))) {
            lines.push(format!(
                "Claude Code {client}, used here last, is too old for Pacer's plugin."
            ));
        }
        lines.push(format!(
            "Run `pacer setup` again once Claude Code is {first} or later."
        ));
        if plan.tells_nothing {
            lines.push(
                "Until then, `pacer setup --statusline` lets the statusline tell the limits."
                    .into(),
            );
        }
        text.part(lines);
    }
    if let (Some(obstacle), None) = (&plan.obstacle, plan.old_client) {
        text.part([
            obstacle_text(here, obstacle),
            "The plugin does nothing while that is so, and works again when it is not, as with"
                .into(),
            "another account.".into(),
        ]);
    }
    if plan.answers_are_kept {
        text.part(ANSWERS_ARE_KEPT);
    }
    for (path, data) in &plan.elsewhere {
        text.part([
            format!(
                "“env” in {} makes Claude Code look for Pacer in",
                here.short(path)
            ),
            format!("{data}, and this shell has it in {}.", here.data.display()),
            "Set PACER_DATA_DIR to the same in both, and run `pacer setup` again.".into(),
        ]);
    }
    if plan.elsewhere.is_empty() && here.is_moved() {
        text.part([
            format!("Pacer's folder is {} in this shell.", here.data.display()),
            "Claude Code has to be started with the same PACER_DATA_DIR or XDG_DATA_HOME, or the"
                .into(),
            "plugin does not find it.".into(),
        ]);
    }
    if plan.step_missing {
        text.part([
            "The program for the statusline is not in this build of Pacer. It is in those from",
            "https://pacer.andrechek.com.",
        ]);
    }
    if plan.agents_missing {
        text.part(["The plugin that pauses Claude is not in this build of Pacer."]);
    }
    match &plan.service {
        Service::NotOurs(path) => text.part([
            format!(
                "{} is not from `pacer setup`, so it stays.",
                here.short(path)
            ),
            "Without it, setup would add a service of its own.".into(),
        ]),
        Service::ByHand(unit, kept) => {
            let mut lines = vec![format!(
                "{} cannot be written: {kept}. It should be:",
                here.short(&unit.path)
            )];
            lines.extend(unit.text.lines().map(|line| format!("  {line}")));
            text.part(lines);
        }
        Service::Impossible(why) => text.part([format!("There is no background service: {why}.")]),
        _ => {}
    }
}

/// For a command to copy. A shell in a container often has no `USER`.
fn user_name() -> String {
    let named = std::env::var("USER").ok().filter(|name| !name.is_empty());
    named.unwrap_or_else(|| "\"$(id -un)\"".to_owned())
}

pub const ASK: &str = "\nGo ahead? [y/N] ";

/// The second question, with all that a yes to it would change.
pub fn offer_agents(here: &Here, plan: &Plan) -> String {
    let mut text = Text::default();
    text.part([
        "Should Pacer also pause Claude before a limit? It tells the agent to commit and",
        "stop, and starts it again when there is room.",
    ]);
    for (path, _, need) in &plan.settings {
        if let Need::Change { entries, .. } = need {
            let path = here.short(path);
            let mut lines = vec![format!("  In {path}, that is")];
            lines.extend(entries.iter().map(|entry| format!("    + {entry}")));
            text.part(lines);
        }
    }
    format!("\n{}\nTurn it on? [y/N] ", text.done())
}

pub const AGENTS_ON: &str = "\nDone. `pacer setup --no-agents` turns it off again.\n";
pub const AGENTS_OFF: &str = "\nIt stays off. `pacer setup --agents` turns it on.\n";

pub const NOBODY_TO_ASK: &str = "
Nothing was changed, as there is no terminal to ask at.
`pacer setup --yes` does it without asking.
";

pub fn done(here: &Here, plan: &Plan, done: &apply::Done) -> String {
    let mut text = Text::default();
    for (path, kept) in &done.settings {
        text.part([
            format!("{} was not changed: {kept}.", here.short(path)),
            "Run `pacer setup` again.".into(),
        ]);
    }
    if let Some(why) = &done.service {
        text.part([
            format!("The background service could not be started: {why}."),
            "Pacer works without it. `pacer setup` tries again.".into(),
        ]);
    }
    if let Some(why) = &done.linger {
        text.part([
            format!("systemd did not let your services run while you are logged out: {why}."),
            format!("To have it: sudo loginctl enable-linger {}", user_name()),
        ]);
    }
    if done.at_login {
        text.part([
            "The background service starts when you next log in: systemd has nothing running for",
            "you yet.",
        ]);
    }
    if done.is_all() {
        let has_plugin = plan.settings.iter().any(|(_, _, need)| {
            let Need::Change { entries, .. } = need else {
                return false;
            };
            let on = |plugin: &Plugin| entries.iter().any(|it| turns_on(it, *plugin));
            Plugin::ALL.iter().any(on)
        });
        text.part(["Done."]);
        if has_plugin {
            text.0.truncate(text.0.len() - 1);
            text.0
                .push_str(" Claude Code uses it in every session that you start from now on.\n");
        }
    }
    text.part([
        "  pacer usage     what was used so far",
        "  pacer doctor    whether everything works",
    ]);
    text.done()
}

/// Nothing to do.
pub fn fine(here: &Here, plan: &Plan) -> String {
    let mut text = Text::default();
    if plan.leaves_work() {
        text.part(["There is nothing that setup can do."]);
    } else {
        text.part(["Pacer is set up, and nothing had to be changed."]);
    }
    notes(here, plan, &mut text);
    text.part(["`pacer doctor` says whether everything works."]);
    text.done()
}

pub fn remove(here: &Here, plan: &remove::Plan) -> Text {
    let mut text = Text::default();
    text.part(["Pacer would take this back:"]);
    for settings in &plan.settings {
        let path = here.short(&settings.path);
        match &settings.back {
            Back::To { change, .. } => {
                let is_step = change
                    .splices
                    .iter()
                    .any(|it| it.old.contains("pacer-statusline"));
                let mut lines = vec![format!("  Pacer's entries in {path}")];
                if is_step {
                    lines.push("    and what it put in front of your statusline".into());
                }
                lines.push("    Everything else in the file stays as it is.".into());
                text.part(lines);
            }
            Back::Delete { .. } => {
                text.part([format!("  {path}, which has nothing else in it")]);
            }
            Back::ByHand(_) => {}
        }
    }
    for folder in &plan.listed {
        text.part([format!(
            "  Pacer in Claude Code's own list of plugins, in {}",
            here.short(&folder.join("plugins"))
        )]);
    }
    if let Some(unit) = &plan.unit {
        text.part([format!(
            "  The background service, {}",
            here.short(&unit.path)
        )]);
    }
    if plan.lingering {
        text.part(["  That your services run while you are logged out (loginctl disable-linger)"]);
    }
    if plan.copies {
        text.part([format!(
            "  The plugins and the inbox in {}",
            here.short(&here.data)
        )]);
    }
    for settings in &plan.settings {
        if let Back::ByHand(why) = &settings.back {
            text.part([
                format!("{} stays as it is: {why}.", here.short(&settings.path)),
                "Take out everything there with “pacer-” in it. Until then it does nothing.".into(),
            ]);
        }
    }
    text
}

pub fn removed(here: &Here, plan: &remove::Plan, done: &remove::Done) -> String {
    let mut text = Text::default();
    for (path, kept) in &done.settings {
        text.part([format!("{} was not changed: {kept}.", here.short(path))]);
    }
    if let Some(why) = &done.service {
        text.part([format!(
            "The background service could not be removed: {why}."
        )]);
    }
    if let Some(why) = &done.linger {
        text.part([
            format!("systemd still lets your services run while you are logged out: {why}."),
            format!("To end that: sudo loginctl disable-linger {}", user_name()),
        ]);
    }
    if !done.is_all() {
        text.part(["`pacer setup --remove` tries again."]);
        return text.done();
    }
    let left = plan
        .settings
        .iter()
        .any(|it| matches!(it.back, Back::ByHand(_)));
    text.part([if left {
        "The rest is as it was before `pacer setup`."
    } else {
        "Everything is as it was before `pacer setup`."
    }]);
    for folder in &done.listed {
        let folder = here.short(&folder.join("plugins"));
        text.part([
            format!("Claude Code still has Pacer in its own list, in {folder}."),
            "It does nothing there. This takes it out:".into(),
            format!("  {}", listed::COMMAND),
        ]);
    }
    if Pacer::has_store(&here.data) {
        text.part([format!("Your history stays in {}.", here.short(&here.data))]);
    }
    let notes = here.places.home.join(".claude/pace");
    if notes.is_dir() {
        text.part([format!(
            "So do the notes of `pacer gate` about pauses, in {}.",
            here.short(&notes)
        )]);
    }
    text.done()
}

pub const NOT_SET_UP: &str = "Pacer is not set up here, so there is nothing to take back.\n";
