//! What an answer may be missing, and why. Nothing, most of the time.

use pacer_domain::Day;
use pacer_engine::usage::Report;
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
    if let Some(error) = pacer.prices.broken() {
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

/// Whoever publishes the prices confirms them once a week at least.
const CONFIRMED: i64 = 7;
/// Prices change every few months.
const OLD: i64 = 30;

/// Where a cost that is shown can be wrong because the prices are old: a model has none, or
/// the use goes on for long after they were checked. `last` is the last day shown.
pub fn old_prices(
    checked: Option<Day>,
    last: Day,
    today: Day,
    report: &Report,
    can_ask: bool,
) -> Option<Note> {
    let Day(days) = Day(today.0 - checked?.0);
    let misses_one = !report.unpriced.is_empty() && days > CONFIRMED;
    let is_later = report.total.requests > 0 && last.0 - checked?.0 > OLD;
    let more = match can_ask {
        true => "`pacer daemon` looks for newer ones, unless `pacer online` says it may not",
        false => "a newer Pacer brings newer ones",
    };
    (misses_one || is_later).then(|| Note {
        code: "old_prices",
        behind: false,
        text: format!(
            "The prices are from {}. Later ones are not in these costs; {more}.",
            checked.unwrap_or(today)
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_prices_are_said_where_they_matter() {
        let report = |requests, unpriced: &[(Option<String>, u64)]| Report {
            as_of: Default::default(),
            rows: vec![],
            total: pacer_domain::Usage {
                requests,
                ..Default::default()
            },
            unpriced: unpriced.to_vec(),
            only: vec![],
        };
        let today = Day(20_000);
        let is_said = |checked, last, report| {
            old_prices(Some(Day(checked)), Day(last), today, &report, true).is_some()
        };
        let new_model = [(Some("model-z".to_owned()), 3)];
        // As fresh as they come.
        assert!(!is_said(19_993, 20_000, report(5, &new_model)));
        assert!(is_said(19_992, 20_000, report(5, &new_model)));
        assert!(!is_said(19_970, 20_000, report(5, &[])));
        assert!(is_said(19_969, 20_000, report(5, &[])));
        // Of last year, when they were right.
        assert!(!is_said(19_000, 19_020, report(5, &[])));
        assert!(!is_said(19_000, 20_000, report(0, &[])));
        let note = old_prices(Some(Day(19_000)), today, today, &report(5, &[]), false);
        let expected = "The prices are from 2022-01-08. Later ones are not in these costs; a \
                        newer Pacer brings newer ones.";
        assert_eq!(note.unwrap().text, expected);
    }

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
