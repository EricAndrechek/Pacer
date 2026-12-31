//! What an answer may be missing, and why. Nothing, most of the time.

use pacer_domain::{Day, Zone};
use pacer_engine::missing::{Missing, Unknown, What};
use pacer_engine::usage::Report;
use pacer_engine::{Freshness, State};
use pacer_ports::{Pass, SourceError};

use crate::missing::{ISSUES, gone, unknown};
use crate::open::{Pacer, help};
use crate::setup::{Differs, Here};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    /// Stays the same, for programs.
    pub code: &'static str,
    pub text: String,
    pub lacks: Lacks,
}

/// What is not in an answer with such a note.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lacks {
    /// It is only shown less well.
    Nothing,
    /// Something that is there and was not read.
    Unread,
    /// Something that was read and not understood.
    Understanding,
}

/// What a source left for another time.
pub fn left_out(pass: &Pass, agent: &str) -> Vec<Note> {
    let mut notes = Vec::new();
    let some = |count: u64, one: &str, more: &str| match count {
        1 => format!("One {one}"),
        _ => format!("{} {more}", super::grouped(count)),
    };
    if pass.unread > 0 {
        let files = some(pass.unread, "file or folder", "files or folders");
        notes.push(Note {
            code: "not_opened",
            lacks: Lacks::Unread,
            text: format!(
                "{files} of {agent} could not be opened, so requests may be missing here."
            ),
        });
    }
    if pass.newer > 0 {
        let messages = some(pass.newer, "message", "messages");
        notes.push(Note {
            code: "older_than_plugin",
            lacks: Lacks::Nothing,
            text: format!(
                "Pacer is older than its plugin for {agent}. {messages} about your limits will \
                 be read once Pacer is updated."
            ),
        });
    }
    notes
}

/// Where the service reads, if that is another place than was looked in.
fn elsewhere() -> String {
    let found = Differs::claude().zip(Here::find().ok());
    found.map_or(String::new(), |(differs, here)| {
        format!(" {} {}", differs.text(&here), differs.advice())
    })
}

/// What an agent says in a way that this Pacer does not know.
fn not_understood(of: &Unknown, agent: &str, zone: &Zone) -> Note {
    let what = unknown(of, agent, zone);
    let then = match of.gone {
        true => gone(of),
        false => {
            format!("Run `pacer update`. If it is still said then, please tell us: {ISSUES}")
        }
    };
    Note {
        code: match of.what {
            What::Lines { .. } => "not_understood",
            What::Tokens(_) | What::Numbers(_) => "uncounted",
        },
        lacks: Lacks::Understanding,
        text: format!("{what} {then}"),
    }
}

pub fn notes(
    fresh: &Freshness,
    missing: &Missing,
    pacer: &Pacer,
    zone: &Zone,
    about_projects: bool,
) -> Vec<Note> {
    let mut notes = Vec::new();
    let unread = |code, text| Note {
        code,
        text,
        lacks: Lacks::Unread,
    };
    match &fresh.state {
        State::CaughtUp | State::Stopped => {}
        State::Daemon => notes.push(unread(
            "daemon",
            "The daemon is still reading what is new, so some of it is missing here.".to_owned(),
        )),
        State::OtherCommand => notes.push(unread(
            "another_command",
            "Another pacer command is still reading what is new, so some of it is missing here."
                .to_owned(),
        )),
        State::NotStored(error) => notes.push(unread(
            "not_stored",
            format!(
                "What is new could not be stored, so it is missing here: {error}. {}",
                help(error, &pacer.data.display().to_string())
            )
            .trim_end()
            .to_owned(),
        )),
    }
    let name = |agent: &'_ str| pacer.agent_name(agent).unwrap_or(agent).to_owned();
    for source in &fresh.sources {
        let agent = name(source.provider.as_str());
        match &source.outcome {
            Ok(pass) => notes.extend(left_out(pass, &agent)),
            // That the store stopped it was said above.
            Err(SourceError::Stopped) => {}
            Err(SourceError::Unavailable(why)) => notes.push(unread(
                "nothing_to_read",
                format!("Nothing was read from {agent}: {why}.{}", elsewhere()),
            )),
            Err(error) => notes.push(unread(
                "not_read",
                format!("{agent} could not be read, so the latest may be missing: {error}."),
            )),
        }
    }
    // What is missing nowhere is for `pacer doctor`.
    let unknown = missing.unknown.iter().filter(|it| it.is_use());
    notes.extend(unknown.map(|it| not_understood(it, &name(it.agent.as_str()), zone)));
    let mut add = |code, text| {
        notes.push(Note {
            code,
            text,
            lacks: Lacks::Nothing,
        });
    };
    if let Some(error) = pacer.prices().broken() {
        add(
            "prices",
            format!(
                "The downloaded price list is {error}, so costs follow the one this Pacer came with."
            ),
        );
    }
    if about_projects && fresh.folders_left > 0 {
        add(
            "folders",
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
        lacks: Lacks::Nothing,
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
        let [note] = &left_out(&pass(3), "Agent A")[..] else {
            panic!()
        };
        assert_eq!(
            (note.code, note.lacks),
            ("older_than_plugin", Lacks::Nothing)
        );
        let expected = "Pacer is older than its plugin for Agent A. 3 messages about your \
                        limits will be read once Pacer is updated.";
        assert_eq!(note.text, expected);
    }
}
