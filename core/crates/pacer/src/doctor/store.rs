//! Pacer's folder, the store in it, and whether something new can be stored.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use pacer_engine::{State, Work};
use pacer_platform_native::files::may_write;
use pacer_platform_native::{SystemClock, SystemWatcher};
use pacer_ports::{SourceError, Store, Watcher, WriterRole};
use pacer_source_claude::Inbox;

use super::Check;
use crate::open::Pacer;
use crate::setup::Here;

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
    let mode = fs::metadata(&here.data).map(|found| found.permissions().mode());
    if mode.is_ok_and(|mode| mode & 0o077 != 0) {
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
    let mut pacer = match Pacer::for_usage() {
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
    take_in(here, &mut pacer, checks);
    Some(pacer)
}

fn take_in(here: &Here, pacer: &mut Pacer, checks: &mut Vec<Check>) {
    if here.inbox().is_dir()
        && let Some(claude) = pacer.agents.first_mut()
    {
        let id = pacer.store.id().clone();
        let inbox = Inbox::new(here.inbox(), id, Arc::new(SystemClock));
        claude.sources.push(Arc::new(inbox));
    }
    let fresh = pacer.catch_up(&Work {
        agents: &pacer.agents,
        writer: WriterRole::Command,
        changed: None,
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
            checks.push(Check::ok(
                ABOUT,
                format!("It is in {data}, undamaged, and has everything up to now."),
            ));
        }
    }
    for source in fresh.sources {
        // Claude Code was never used here, which another line says.
        if let Err(error) = source.outcome
            && !matches!(error, SourceError::Unavailable(_))
        {
            checks.push(Check::todo(
                ABOUT,
                format!(
                    "Some of it cannot be read ({}): {error}.",
                    source.source.as_str()
                ),
            ));
        }
    }
}
