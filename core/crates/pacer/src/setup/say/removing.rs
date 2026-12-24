//! What `pacer setup --remove` says.

use super::{Text, user_name};
use crate::open::Pacer;
use crate::setup::remove::{self, Back};
use crate::setup::service::is_app_in_background;
use crate::setup::{Here, listed};

const HELD: &str =
    "All else stays and works until that is done. Then run `pacer setup --remove` again.";

const THE_APPS_STAYS: [&str; 2] = [
    "Pacer.app goes on to count in the background. That is the app's own: to end it, turn off",
    "“Keep counting in the background” in the app's Settings.",
];

pub fn remove(here: &Here, plan: &remove::Plan) -> Text {
    let mut text = Text::default();
    if !plan.is_only_by_hand() {
        text.part(["Pacer would take this back:"]);
    }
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
            Back::ByHand { .. } => {}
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
            "  What else Pacer has in {}, but for your history",
            here.short(&here.data)
        )]);
    }
    if is_app_in_background() {
        text.part(THE_APPS_STAYS);
    }
    for settings in &plan.settings {
        if let Back::ByHand { why, ours } = &settings.back {
            text.part([
                format!("{} stays as it is: {why}.", here.short(&settings.path)),
                "Take out everything there with “pacer-” in it. If otelHeadersHelper has it,"
                    .into(),
                "CLAUDE_CODE_ENABLE_TELEMETRY and what begins with OTEL_ are Pacer's too.".into(),
                if *ours {
                    HELD.into()
                } else {
                    "Until then it does nothing.".into()
                },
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
    if plan.is_held || !done.settings.is_empty() {
        text.part([HELD]);
        return text.done();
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
        .any(|it| matches!(it.back, Back::ByHand { .. }));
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
    let has_store = Pacer::has_store(&here.data);
    if has_store {
        text.part([format!("Your history stays in {}.", here.short(&here.data))]);
    }
    if done.keeps_no {
        text.part(["What you turned off in `pacer telemetry` stays off."]);
    }
    if let Some((place, why)) = &done.tokens {
        text.part([format!(
            "The tokens that Pacer kept are still in {place} ({why}). They can be deleted."
        )]);
    }
    // On a Mac the app's commands keep theirs in the same folder.
    let notes = here.places.home.join(".claude/pace");
    if notes.is_dir() && !cfg!(target_os = "macos") {
        let both = if has_store {
            "Both can be deleted."
        } else {
            "It can be deleted."
        };
        text.part([format!("Also left: {}. {both}", here.short(&notes))]);
    }
    text.done()
}

pub fn not_set_up() -> String {
    let mut text = Text::default();
    text.part(["Pacer is not set up here, so there is nothing to take back."]);
    if is_app_in_background() {
        text.part(THE_APPS_STAYS);
    }
    text.done()
}
