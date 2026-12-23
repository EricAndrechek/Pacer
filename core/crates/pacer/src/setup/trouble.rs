//! Why the background service does not run, in words for the person whose it is.

use pacer_platform_native::services::{Service, User};

use super::Here;
use super::service::{NAME, NO_PROGRAM};
use crate::daemon::log::untimed;

/// How its last run ended, as far as what started it or its own last words say. Like a part of a
/// sentence, without a full stop.
pub fn why(here: &Here, user: &User, service: &Service) -> Option<String> {
    let why = match (service.trouble.as_deref()?, service.ended_with) {
        ("oom-kill", _) => "this computer had no memory left for it".to_owned(),
        ("signal" | "core-dump", _) => "something killed it".to_owned(),
        (_, Some(NO_PROGRAM)) => "its program cannot be started".to_owned(),
        (_, Some(_)) => last_words(&user.log(NAME).ok()?)?,
        _ => return None,
    };
    // As in all of `doctor`, which people paste into issues.
    let home = here.places.home.to_string_lossy();
    Some(why.replace(&*home, "~"))
}

pub fn has_no_program(service: &Service) -> bool {
    service.ended_with == Some(NO_PROGRAM)
}

/// The last sentence of its last run that says why it ended. Of a panic only where it was: the
/// rest of it can hold anything.
fn last_words(log: &str) -> Option<String> {
    // A log of launchd's has the daemon's times at the start of its lines (`daemon::log`).
    let lines = log.lines().rev().map(untimed);
    // As systemd says that a run begins. launchd says nothing, but a run that answered did not
    // end for what is said before that.
    let is_start = |line: &&str| line.starts_with("Started ") || line.starts_with("Answering at ");
    let mut last_run = lines.take_while(|line| !is_start(line));
    last_run.find_map(|line| {
        // As `main` says why it gives up.
        if let Some(why) = line.strip_prefix("pacer: ") {
            return Some(why.trim_end_matches('.').to_owned());
        }
        let (thread, place) = line.split_once(" panicked at ")?;
        let name = thread.strip_prefix("thread '")?.split('\'').next()?;
        let place = place.trim_end_matches(':');
        Some(format!("a mistake in Pacer, in “{name}” at {place}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_reason_is_found_among_what_a_service_says() {
        let log = "Started pacer.service - Pacer, which keeps track of what coding agents use.\n\
                   pacer: A daemon runs already for /home/sam/.local/share/pacer.\n\
                   pacer.service: Main process exited, code=exited, status=1/FAILURE\n";
        let already = "A daemon runs already for /home/sam/.local/share/pacer";
        assert_eq!(last_words(log).as_deref(), Some(already));
        let log = format!(
            "{log}\nthread 'errands' (812) panicked at crates/pacer/src/online.rs:12:5:\n\
             what sam@example.com wrote\n\
             note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n"
        );
        let panic = "a mistake in Pacer, in “errands” at crates/pacer/src/online.rs:12:5";
        assert_eq!(last_words(&log).as_deref(), Some(panic));
        // Of an earlier run.
        let log = format!("{log}Started pacer.service - Pacer.\nAnswering at x.\n");
        assert_eq!(last_words(&log), None);
        // launchd writes nothing of its own between two runs.
        let log = "pacer: Pacer could not start.\nAnswering at x.\n";
        assert_eq!(last_words(log), None);
        // And there the daemon's lines start with the time.
        let log = "2026-12-23T18:30:00.001Z Answering at x.\n\
                   2026-12-23T18:31:00.002Z pacer: A daemon runs already for /Users/sam/data.\n";
        let already = "A daemon runs already for /Users/sam/data";
        assert_eq!(last_words(log).as_deref(), Some(already));
        let log = format!("{log}2026-12-23T18:32:00.003Z Answering at x.\n");
        assert_eq!(last_words(&log), None);
        let log = format!("{log}pacer: A daemon runs already for x.\n");
        assert_eq!(
            last_words(&log).as_deref(),
            Some("A daemon runs already for x")
        );
    }
}
