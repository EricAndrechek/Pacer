//! Whether Claude Code tells the background service of each request. Nobody sees it when it
//! does not: what is missing then are requests that nothing else has.

use std::fs;
use std::os::unix::fs::PermissionsExt;

use pacer_daemon::{Intake, is_free};

use super::Check;
use crate::setup::{Claude, Here, Other, Record, Settings, address};

const ABOUT: &str = "requests";
const SETUP: &str = "pacer setup";

pub fn look(here: &Here, claude: &Claude, record: Option<&Record>, checks: &mut Vec<Check>) {
    checks.extend(claude.tells().then(|| quiet(claude)).flatten());
    let is_wanted = record.is_some_and(|record| record.service && !record.requests_declined);
    for settings in &claude.settings {
        let Ok(there) = &settings.there else { continue };
        let sending = &there.sending;
        let path = here.short(&settings.path);
        if let Some(port) = sending.to {
            checks.push(told(here, settings, port));
            checks.extend(open_to_others(here, settings));
        } else if let Some(name) = sending.other.as_ref().filter(|_| is_wanted) {
            checks.push(Check::note(
                ABOUT,
                format!("“{name}” in {path} is not Pacer's, so telemetry is left alone."),
            ));
        } else if is_wanted && claude.is_old().is_none() {
            let not = Check::note(
                ABOUT,
                format!("{path} does not have Claude Code tell of those that no transcript has."),
            );
            checks.push(match &claude.telemetry {
                // What an organization has decided is nothing to act on.
                Some(_) => not,
                None => not.run("pacer setup --background-requests"),
            });
        }
    }
}

/// Where the settings send them, and whether Pacer is there.
fn told(here: &Here, settings: &Settings, port: u16) -> Check {
    let path = here.short(&settings.path);
    let goes_there = |intake: &Intake| {
        let there = settings.there.as_ref();
        there.is_ok_and(|there| there.sending.goes_to(address(intake)))
    };
    if !matches!(Intake::read(&here.data), Ok(Some(intake)) if goes_there(&intake)) {
        let text = format!("{path} has Claude Code send them where Pacer does not expect them.");
        return Check::todo(ABOUT, text).run(SETUP);
    }
    let about = pacer_client::any_daemon(&here.data);
    let listens = about.as_ref().and_then(|about| about.telemetry.as_ref());
    let Some(listens) = listens.filter(|it| it.port == port) else {
        return if is_free(port) {
            Check::note(
                ABOUT,
                "Nobody takes in what Claude Code tells of them while the daemon does not run.",
            )
        } else {
            // It may be one of another person on this computer, who sees what comes.
            Check::todo(
                ABOUT,
                format!(
                    "Another program has port {port}, where Claude Code sends them. Setup takes \
                     another port and another token. Until then that program can be told of them."
                ),
            )
            .run(SETUP)
        };
    };
    let mut text = "Claude Code tells of each as it is made.".to_owned();
    let messages = |number| match number {
        1 => "1 message was".to_owned(),
        _ => format!("{number} messages were"),
    };
    if listens.dropped > 0 {
        text += &format!(
            " {} thrown away, as more came than the service can keep until they are stored.",
            messages(listens.dropped)
        );
    }
    if listens.refused > 0 {
        text += &format!(
            " {} refused: the token or the form was wrong.",
            messages(listens.refused)
        );
    }
    match listens.dropped + listens.refused {
        0 => Check::ok(ABOUT, text),
        _ => Check::note(ABOUT, text),
    }
}

/// Setup sees the shell it runs in and no other. Somebody can have telemetry set up for one
/// folder alone.
fn quiet(claude: &Claude) -> Option<Check> {
    let other = Other::here(claude)?;
    let text = format!(
        "“{}” is set in this shell, and Claude Code's settings go before it: with Pacer's in \
         them, what it is for gets nothing.",
        other.name
    );
    Some(Check::todo(ABOUT, text).run("pacer setup --no-background-requests"))
}

/// Claude Code or a tool for dotfiles can have written the file again.
fn open_to_others(here: &Here, settings: &Settings) -> Option<Check> {
    let mode = fs::metadata(&settings.path).ok()?.permissions().mode();
    let path = here.short(&settings.path);
    (mode & 0o077 != 0).then(|| {
        let text = format!("Others on this computer can read {path}, which has a token in it.");
        Check::todo(ABOUT, text).run(format!("chmod 600 {path}"))
    })
}
