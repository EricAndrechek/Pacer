//! What an answer may be missing, and why. Nothing, most of the time.

use pacer_engine::{Freshness, State};
use pacer_ports::{Pass, SourceError};

use crate::open::Pacer;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    /// Stays the same, for programs.
    pub code: &'static str,
    pub text: String,
    /// Whether requests may be missing, and not only be shown less well.
    pub behind: bool,
}

/// What a source came upon and could not use: the code, whether requests may be missing,
/// and the text.
pub fn left_out(pass: &Pass, agent: &str) -> Vec<(&'static str, bool, String)> {
    let mut notes = Vec::new();
    let some = |count: u64, one: &str, more: &str| match count {
        1 => format!("One {one}"),
        _ => format!("{} {more}", super::grouped(count)),
    };
    if pass.skipped > 0 {
        let lines = some(pass.skipped, "line", "lines");
        notes.push((
            "not_understood",
            true,
            format!("{lines} of {agent} could not be understood, so requests may be missing here."),
        ));
    }
    if pass.unread > 0 {
        let files = some(pass.unread, "file or folder", "files or folders");
        notes.push((
            "not_opened",
            true,
            format!("{files} of {agent} could not be opened, so requests may be missing here."),
        ));
    }
    if pass.newer > 0 {
        let messages = some(pass.newer, "message", "messages");
        notes.push((
            "older_than_plugin",
            false,
            format!(
                "Pacer is older than its plugin for {agent}. {messages} about your limits will \
                 be read once Pacer is updated."
            ),
        ));
    }
    if !pass.uncounted.is_empty() {
        let mut names: Vec<_> = pass.uncounted.iter().map(String::as_str).collect();
        if names.len() > 3 {
            names.truncate(3);
            names.push("more");
        }
        let names = names.join(", ");
        notes.push((
            "uncounted",
            false,
            format!(
                "{agent} reports something this Pacer does not count ({names}), so more may have \
                 been used than is shown."
            ),
        ));
    }
    notes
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
            Ok(pass) => {
                for (code, behind, text) in left_out(pass, agent) {
                    add(code, behind, text);
                }
            }
            // That the store stopped it was said above.
            Err(SourceError::Stopped) => {}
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plugin_newer_than_pacer_is_said_and_makes_no_use_missing() {
        let pass = |newer| Pass {
            newer,
            ..Pass::default()
        };
        assert_eq!(left_out(&pass(0), "Agent A"), []);
        let [(code, behind, text)] = &left_out(&pass(3), "Agent A")[..] else {
            panic!()
        };
        assert_eq!((*code, *behind), ("older_than_plugin", false));
        let expected = "Pacer is older than its plugin for Agent A. 3 messages about your \
                        limits will be read once Pacer is updated.";
        assert_eq!(text, expected);
    }
}
