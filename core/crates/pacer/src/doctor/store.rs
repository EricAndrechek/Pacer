//! Pacer's folder, the store in it, and whether something new can be stored.

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use pacer_engine::{State, Work};
use pacer_platform_native::SystemWatcher;
use pacer_platform_native::files::{may_write, user};
use pacer_ports::{Pass, SourceError, Watcher, WriterRole};

use super::Check;
use crate::open::Pacer;
use crate::setup::{Here, folder_doubt};
use crate::usage::left_out;

const ABOUT: &str = "store";

/// The store, if there is one that can be read, with everything taken in that can be.
pub fn look(here: &Here, checks: &mut Vec<Check>) -> Option<Pacer> {
    let data = here.short(&here.data);
    if !here.data.is_dir() {
        checks.push(Check::note(
            ABOUT,
            "There is none yet: `pacer usage` makes it.",
        ));
        return None;
    }
    if let Some(doubt) = folder_doubt(here) {
        let mut check = Check::todo(ABOUT, doubt.instead());
        check.run.extend(doubt.run);
        checks.push(check);
    }
    let found = fs::metadata(&here.data);
    // A folder that others may write in, or that is another's, is said above.
    let is_own = found.as_ref().is_ok_and(|found| found.uid() == user());
    let mode = found.map(|found| found.permissions().mode());
    if is_own && mode.is_ok_and(|mode| mode & 0o077 != 0 && mode & 0o022 == 0) {
        checks.push(
            Check::todo(
                ABOUT,
                format!("Others on this computer can look into {data}."),
            )
            .run(format!("chmod 700 {data}")),
        );
    }
    // Watching it fails where other computers could write to it too.
    if let Err(error) = SystemWatcher.watch(std::slice::from_ref(&here.data), Box::new(|_| {}))
        && error.to_string().contains("drive")
    {
        checks.push(Check::todo(
            ABOUT,
            format!(
                "{data} is on a network or shared drive, where the store can be slow or be \
                 damaged. Set PACER_DATA_DIR to a folder on a disk of this computer, for Claude \
                 Code too, and run `pacer setup` again."
            ),
        ));
    }
    if !Pacer::has_store(&here.data) {
        checks.push(Check::note(
            ABOUT,
            "Nothing was read yet: `pacer usage` reads what there is.",
        ));
        return None;
    }
    let pacer = match Pacer::for_usage() {
        Ok(pacer) => pacer,
        Err(failure) => {
            checks.push(Check::unknown(ABOUT, failure.message));
            return None;
        }
    };
    if let Err(error) = pacer.store.check() {
        checks.push(Check::todo(
            ABOUT,
            format!(
                "{error}. Move store.sqlite out of {data}: the next command reads everything \
                 again that Claude Code still has."
            ),
        ));
        return Some(pacer);
    }
    take_in(here, &pacer, checks);
    Some(pacer)
}

fn take_in(here: &Here, pacer: &Pacer, checks: &mut Vec<Check>) {
    let fresh = pacer.catch_up(&Work {
        agents: &pacer.agents,
        writer: WriterRole::Command,
        changed: None,
        pushed: &[],
        patience: Duration::from_secs(2),
        looking: Duration::from_millis(500),
        stopping: &AtomicBool::new(false),
    });
    let data = here.short(&here.data);
    match fresh.state {
        State::NotStored(error) => {
            let is_read_only = !may_write(&here.data);
            let text = if is_read_only {
                format!("Nothing new can be stored, as {data} cannot be written.")
            } else {
                format!("Nothing new can be stored: {error}.")
            };
            checks.push(Check::todo(ABOUT, text));
        }
        State::Daemon | State::OtherCommand => checks.push(Check::note(
            ABOUT,
            "Another Pacer is taking in what is new, and it takes a while.",
        )),
        State::CaughtUp | State::Stopped => {
            let passes = fresh.sources.iter().map(|source| source.outcome.as_ref());
            let is_whole = |pass: &Pass| pass.skipped == 0 && pass.unread == 0;
            let has_all = passes.flatten().all(is_whole);
            checks.push(Check::ok(
                ABOUT,
                format!(
                    "It is in {data}, undamaged{}.",
                    if has_all {
                        ", and has everything up to now"
                    } else {
                        ""
                    }
                ),
            ));
        }
    }
    for source in fresh.sources {
        let agent = pacer.agent_name(source.provider.as_str());
        let agent = agent.unwrap_or(source.provider.as_str());
        match source.outcome {
            Ok(pass) => {
                let notes = left_out(&pass, agent).into_iter();
                checks.extend(notes.map(|(code, _, text)| note(code, text)));
            }
            // Claude Code was never used here, which another line says.
            Err(SourceError::Unavailable(_)) => {}
            Err(error) => checks.push(Check::todo(
                ABOUT,
                format!(
                    "Some of it cannot be read ({}): {error}.",
                    source.source.as_str()
                ),
            )),
        }
    }
}

/// A note of `pacer usage`, with whether the person can do something about it.
fn note(code: &str, text: String) -> Check {
    match code {
        "not_opened" => Check::todo(ABOUT, text),
        "older_than_plugin" => Check::todo("plugin", text),
        _ => Check::note(ABOUT, text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doctor::State::{Note, Todo};

    #[test]
    fn what_a_source_could_not_use_is_said_and_some_of_it_is_to_do() {
        let pass = Pass {
            skipped: 2,
            unread: 1,
            newer: 3,
            uncounted: ["frobs".to_owned()].into(),
            ..Pass::default()
        };
        let notes = left_out(&pass, "Agent A").into_iter();
        let checks: Vec<_> = notes.map(|(code, _, text)| note(code, text)).collect();
        let states: Vec<_> = checks.iter().map(|it| (it.about, it.state)).collect();
        let expected = [
            (ABOUT, Note),
            (ABOUT, Todo),
            ("plugin", Todo),
            (ABOUT, Note),
        ];
        assert_eq!(states, expected);
        assert!(checks[0].text.starts_with("2 lines of Agent A"));
    }
}
