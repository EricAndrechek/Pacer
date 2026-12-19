//! What an answer may be missing, and why. Nothing, most of the time.

use pacer_engine::{Freshness, State};
use pacer_ports::SourceError;

use crate::open::Pacer;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    /// Stays the same, for programs.
    pub code: &'static str,
    pub text: String,
    /// Whether requests may be missing, and not only be shown less well.
    pub behind: bool,
}

pub fn notes(fresh: &Freshness, pacer: &Pacer, about_projects: bool) -> Vec<Note> {
    let mut notes = Vec::new();
    let mut add = |code, behind, text| notes.push(Note { code, text, behind });
    match &fresh.state {
        State::CaughtUp | State::Stopped => {}
        State::Daemon => add(
            "daemon",
            true,
            "The daemon is still reading what is new, so some of it is missing here.".to_owned(),
        ),
        State::OtherCommand => add(
            "another_command",
            true,
            "Another pacer command is still reading what is new, so some of it is missing here."
                .to_owned(),
        ),
        State::NotStored(error) => add(
            "not_stored",
            true,
            format!("What is new could not be stored, so it is missing here: {error}."),
        ),
    }
    for source in &fresh.sources {
        let agent = pacer.agent_name(source.provider.as_str());
        let agent = agent.unwrap_or(source.provider.as_str());
        match &source.outcome {
            // That the store stopped it was said above.
            Ok(_) | Err(SourceError::Stopped) => {}
            Err(SourceError::Unavailable(why)) => add(
                "nothing_to_read",
                true,
                format!("Nothing was read from {agent}: {why}."),
            ),
            Err(error) => add(
                "not_read",
                true,
                format!("{agent} could not be read, so the latest may be missing: {error}."),
            ),
        }
    }
    if let Some(error) = pacer.prices_broken {
        add(
            "prices",
            false,
            format!(
                "The downloaded price list is {error}, so costs follow the one this Pacer came with."
            ),
        );
    }
    if about_projects && fresh.folders_left > 0 {
        add(
            "folders",
            false,
            format!(
                "{} folders were not looked at yet and may belong to another project. The next \
                 command goes on.",
                super::grouped(fresh.folders_left as u64)
            ),
        );
    }
    notes
}
