//! Pacer's folder, the store in it, and whether something new can be stored.

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use pacer_engine::{State, Work};
use pacer_platform_native::SystemWatcher;
use pacer_platform_native::files::{may_write, user};
use pacer_ports::{SourceError, StoreError, Watcher, WriterRole};

use super::Check;
use crate::open::{Pacer, help};
use crate::setup::{Here, folder_doubt};
use crate::usage::{Note, left_out};

pub const ABOUT: &str = "store";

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
        State::NotStored(error) => checks.push(cannot_store(&error, &data, !may_write(&here.data))),
        State::Daemon | State::OtherCommand => checks.push(Check::note(
            ABOUT,
            "Another Pacer is taking in what is new, and it takes a while.",
        )),
        State::CaughtUp | State::Stopped => {
            let passes = fresh.sources.iter().map(|source| source.outcome.as_ref());
            let has_all = passes.flatten().all(|pass| pass.unread == 0);
            checks.push(Check::ok(
                ABOUT,
                format!(
                    "It is in {data}, undamaged{}.",
                    if has_all {
                        ", and all there is up to now was read"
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
                checks.extend(left_out(&pass, agent).into_iter().map(check));
                checks.extend(thrown_away(pass.skipped));
            }
            // Claude Code was never used here, or nothing could be stored: another line
            // says it.
            Err(SourceError::Unavailable(_) | SourceError::Stopped) => {}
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

fn cannot_store(error: &StoreError, data: &str, is_read_only: bool) -> Check {
    let check = match error {
        // Also where the system has no word for it.
        _ if is_read_only => {
            let why = format!("{data} cannot be written");
            Check::todo(ABOUT, format!("Nothing new can be stored, as {why}."))
        }
        error => {
            let text = format!("Nothing new can be stored: {error}. {}", help(error, data));
            Check::todo(ABOUT, text.trim_end())
        }
    };
    match error {
        StoreError::Full => check.run(format!("df -h {data}")),
        _ => check,
    }
}

/// Messages, as a line of a transcript that cannot be read stays and is known to the store.
fn thrown_away(messages: u64) -> Option<Check> {
    let text = match messages {
        0 => return None,
        1 => "One message about your limits could not be read and is gone.".to_owned(),
        more => format!("{more} messages about your limits could not be read and are gone."),
    };
    Some(Check::note(ABOUT, text))
}

/// A note of `pacer usage`, with whether the person can do something about it.
fn check(note: Note) -> Check {
    match note.code {
        "not_opened" => Check::todo(ABOUT, note.text),
        "older_than_plugin" => Check::todo("plugin", note.text),
        _ => Check::note(ABOUT, note.text),
    }
}

#[cfg(test)]
mod tests {
    use pacer_ports::Pass;

    use super::*;
    use crate::doctor::State::Todo;

    #[test]
    fn what_a_source_left_is_said_with_what_it_is_about() {
        let pass = Pass {
            unread: 1,
            newer: 3,
            ..Pass::default()
        };
        let checks = left_out(&pass, "Agent A").into_iter().map(check);
        let states: Vec<_> = checks.map(|it| (it.about, it.state)).collect();
        assert_eq!(states, [(ABOUT, Todo), ("plugin", Todo)]);
        let text = |messages| thrown_away(messages).map(|it| it.text);
        assert_eq!(text(0), None);
        assert!(text(1).is_some_and(|text| text.starts_with("One message about")));
    }

    #[test]
    fn why_nothing_is_stored_is_said_in_words_with_what_to_do() {
        let full = cannot_store(&StoreError::Full, "~/data", false);
        assert_eq!(
            full.text,
            "Nothing new can be stored: the disk is full. Make some room on the disk that ~/data \
             is on."
        );
        assert_eq!(
            (full.state, &full.run[..]),
            (Todo, &["df -h ~/data".to_owned()][..])
        );
        let other = StoreError::Failed {
            what: "storing a batch",
            code: Some(1),
        };
        let other = cannot_store(&other, "~/data", false);
        assert_eq!(
            other.text,
            "Nothing new can be stored: storing a batch failed (code 1)."
        );
        let read_only = cannot_store(&StoreError::ReadOnly, "~/data", true);
        assert_eq!(
            read_only.text,
            "Nothing new can be stored, as ~/data cannot be written."
        );
    }
}
