//! What setup says: what it would do, what it did, and what is left to the person.

use std::path::Path;

use pacer_platform_native::services;
use pacer_source_claude::ClientVersion;
use pacer_source_claude::settings::Plugin;

use super::claude::{Need, Obstacle};
use super::environment::without_private;
use super::plan::{Plan, Service, Why};
use super::requests::{Not, Other, Requests};
use super::service::{NAME, is_in_app, log_command, other_on_path, typed_out};
use super::{Here, apply};
use crate::doctor::wrapped;
use crate::update::once_a_daemon_runs;

mod removing;
mod sending;

pub use removing::{not_set_up, remove, removed};
use sending::sending;

/// Why a limit is missing, and which. The statusline has no more to tell.
pub const ANSWERS_ARE_KEPT: [&str; 3] = [
    "Claude Code keeps Claude's answers from plugins here, as it does for an",
    "organization's login or settings. So Pacer knows the limits that all models share,",
    "and not a model's own.",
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
            entries,
            gone,
            in_front,
            ..
        } = need
        {
            let mut lines = settings(
                here,
                plan,
                (path, behind.as_deref()),
                entries,
                in_front.as_deref(),
            );
            lines.extend(requests(plan, entries, gone));
            lines.push("    Everything else in the file stays as it is.".into());
            text.part(lines);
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
        Service::InVain(unit) => text.part([
            &format!(
                "  Take the background service away, {}",
                here.short(&unit.path)
            ),
            "    Pacer.app counts in the background already, and only one of the two can.",
        ]),
        _ => {}
    }
    if plan.linger {
        text.part([
            "  Let your services run while you are logged out (loginctl enable-linger)",
            "    Otherwise the background service ends with your last session here.",
        ]);
    }
    match plan.alerts {
        Some(true) => {
            text.part(["  Turn alerts on: Pacer tells you when a limit fills"]);
        }
        Some(false) => text.part(["  Turn alerts off"]),
        None => {}
    }
    if let Some(variable) = plan.telemetry_off {
        text.part([format!(
            "  Tell Pacer's makers nothing, as {variable} says (`pacer telemetry on` undoes that)"
        )]);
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
    if let Some(sending) = sending(here, plan) {
        text.part(sending);
    }
    text.part(["`pacer setup --remove` puts all of it back."]);
    text
}

fn shown(entries: &[String]) -> impl Iterator<Item = String> {
    let lines = entries.iter().flat_map(|entry| entry.lines());
    lines.map(|line| format!("    + {line}"))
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
    lines.extend(shown(entries));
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
    lines
}

/// What goes into the file or comes out of it for Claude Code to tell of its requests.
fn requests(plan: &Plan, entries: &[String], gone: &[&str]) -> Vec<String> {
    if !gone.is_empty() {
        let mut lines: Vec<String> = gone.iter().map(|name| format!("    - {name}")).collect();
        lines.push("    Claude Code does not tell Pacer of each request any more.".into());
        return lines;
    }
    if !matches!(plan.requests, Requests::On(..))
        || !entries.iter().any(|it| it.starts_with("\"env\""))
    {
        return vec![];
    }
    vec![
        "    Claude Code tells the background service of each request: how long it took, and"
            .into(),
        "    those that no transcript has, as for titles and summaries. Pacer keeps nothing of"
            .into(),
        "    what is said in them. The token that lets it in is in Pacer's folder and not in this"
            .into(),
        "    file. To leave all of it out: `pacer setup --no-background-requests`.".into(),
    ]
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

pub fn obstacle_text(here: &Here, obstacle: &Obstacle) -> String {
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
    if let Some(path) = &plan.readings_off_in {
        text.part([format!(
            "“pacer-readings@pacer-local” is turned off in {}, so Pacer leaves it off.",
            here.short(path)
        )]);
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
    // Said below, with what it comes to.
    let differs = plan.differs.as_ref().map(|differs| differs.name);
    if plan.kept.iter().any(|name| Some(*name) != differs) {
        // Never what they are: an address can have a password in it.
        text.part([
            format!("Kept from last time: {}.", plan.kept.join(", ")),
            format!(
                "This shell does not have that. `{}= pacer setup` takes it away.",
                plan.kept[0]
            ),
        ]);
    }
    if let Some(differs) = &plan.differs {
        let mut lines = wrapped(&differs.text(here), 80);
        lines.push("Have this shell go by the service, or the service by this shell:".into());
        let commands = differs.for_this_shell().into_iter();
        let commands = commands.chain([differs.for_the_service()]);
        lines.extend(commands.map(|command| format!("  {command}")));
        text.part(lines);
    }
    let folder = ["PACER_DATA_DIR", "XDG_DATA_HOME"];
    if plan.kept.iter().any(|name| folder.contains(name)) {
        text.part([
            format!(
                "So Pacer's folder is {}. Set the same for your shells, or",
                here.data.display()
            ),
            "commands like `pacer usage` keep another history, and where Claude Code is started,"
                .into(),
            "or the plugin does not find it.".into(),
        ]);
    } else if plan.elsewhere.is_empty() && here.is_moved() {
        text.part([
            format!("Pacer's folder is {} in this shell.", here.data.display()),
            "Claude Code has to be started with the same PACER_DATA_DIR or XDG_DATA_HOME, or the"
                .into(),
            "plugin does not find it.".into(),
        ]);
    }
    let not_told = not_told(here, plan);
    if !not_told.is_empty() {
        text.part(not_told);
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
            let (unit, left_out) = without_private(&unit.text);
            lines.extend(unit.iter().map(|line| format!("  {line}")));
            text.part(lines);
            if !left_out.is_empty() {
                text.part([
                    format!(
                        "In place of ... goes what this shell has: {}.",
                        left_out.join(", ")
                    ),
                    "It is not shown, as a password can be in it: let only you read the file."
                        .into(),
                ]);
            }
        }
        Service::Impossible(why) => text.part([format!("There is no background service: {why}.")]),
        Service::OfTheApp if is_in_app() => text.part([
            "The background service is not added here: this program is part of an app, which looks",
            "after it.",
        ]),
        Service::OfTheApp => text.part([
            "The background service is not added here: Pacer.app counts in the background already,",
            "and only one can.",
        ]),
        _ => {}
    }
    if let Some(other) = other_on_path() {
        text.part([
            format!(
                "`pacer` is another program here, {}, and stays it.",
                here.short(&other)
            ),
            "For this one, type its path wherever `pacer` is said:".into(),
            format!("  {}", typed_out(&here.places)),
        ]);
    }
}

/// Why nothing is told of some requests, where somebody could wonder.
fn not_told(here: &Here, plan: &Plan) -> Vec<String> {
    let other = |name: &str, place: &str| {
        vec![
            format!("“{name}” is set in {place}, so Pacer leaves"),
            "telemetry alone, and Claude Code does not tell it of each request.".into(),
        ]
    };
    let mut lines = match &plan.requests {
        Requests::Off(Not::Other(Other { name, file })) => {
            let file = file.as_ref().map(|file| here.short(file));
            other(name, file.as_deref().unwrap_or("this shell"))
        }
        Requests::Off(Not::NoService {
            are_asked_for: true,
        }) => vec![
            "Claude Code can tell of its requests only where Pacer's background service runs."
                .into(),
        ],
        _ => vec![],
    };
    for (path, name) in &plan.apart {
        lines.extend(other(name, &here.short(path)));
    }
    if let Some(why) = &plan.requests_trouble {
        lines.push(format!(
            "Claude Code cannot tell Pacer of each request: {why}."
        ));
    }
    lines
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
            lines.extend(shown(entries));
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

pub fn silent(how: &apply::Silent) -> String {
    match how {
        apply::Silent::Ended(Some(why)) => format!("The background service ended: {why}."),
        apply::Silent::Ended(None) => "The background service was started and ended.".into(),
        apply::Silent::NotYet => {
            "The background service was started and does not answer yet.".into()
        }
    }
}

pub fn done(here: &Here, plan: &Plan, done: &apply::Done) -> String {
    let mut text = Text::default();
    for (path, kept) in &done.settings {
        text.part([
            format!("{} was not changed: {kept}.", here.short(path)),
            "Run `pacer setup` again.".into(),
        ]);
    }
    if let Some(why) = &done.service {
        let (what, else_) = match plan.service {
            Service::InVain(_) => ("removed", "It does no harm."),
            _ => ("started", "Pacer works without it."),
        };
        text.part([
            format!("The background service could not be {what}: {why}."),
            format!("{else_} `pacer setup` tries again."),
        ]);
    }
    if let Some(how) = &done.silent {
        text.part([
            silent(how),
            "Pacer works without it. `pacer doctor` looks again, and its log is here:".into(),
            format!("  {}", log_command(&here.places)),
        ]);
    }
    if let Some(why) = &done.linger {
        text.part([
            format!("systemd did not let your services run while you are logged out: {why}."),
            format!("To have it: sudo loginctl enable-linger {}", user_name()),
        ]);
    }
    if let Some(why) = &done.telemetry {
        // A warning: the copy beside the store holds the no here.
        text.part([
            "Pacer tells its makers nothing from here, but that could not be stored in its"
                .to_owned(),
            format!("settings yet. `pacer setup` tries again. {why}"),
        ]);
    }
    if done.at_login {
        text.part([
            format!(
                "The background service starts when you next log in: {} has nothing running",
                services::NAME
            ),
            "for you yet.".into(),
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
        let by_hand: Vec<_> = plan
            .settings
            .iter()
            .filter(|(_, _, need)| matches!(need, Need::ByHand { .. }))
            .map(|(path, _, _)| here.short(path))
            .collect();
        if !by_hand.is_empty() {
            // What was left for the person is not done, and the lines are far up by now.
            text.part([format!(
                "Not done yet: add the lines above to {} yourself.",
                by_hand.join(" and ")
            )]);
        } else if plan.leaves_work() {
            text.part(["Not done yet: what is said above is left for you."]);
        } else {
            text.part(["Done."]);
        }
        if has_plugin && !plan.leaves_work() {
            text.0.truncate(text.0.len() - 1);
            text.0
                .push_str(" Claude Code uses it in every session that you start from now on.\n");
        }
    }
    let pacer = typed_out(&here.places);
    text.part([
        format!("  {pacer} usage     what was used so far"),
        format!("  {pacer} doctor    whether everything works"),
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
