//! `pacer doctor`: looks at everything that has to be right, and says what to do where it
//! is not. It repairs nothing itself.
//!
//! What it says gets pasted into issues. So accounts are named by the first letters of
//! their ids, as `pacer accounts` does, files by their place in the home folder, and
//! nothing is quoted that Pacer did not write.

mod alerts;
mod claude;
mod daemon;
mod keychain;
mod limits;
mod port;
mod requests;
mod spare;
mod store;
mod time;
mod transcripts;
mod updates;

use std::ffi::OsString;
use std::fmt::Write;
use std::path::Path;

use lexopt::prelude::{Long, Short};
use pacer_api::Moment;
use pacer_platform_native::SystemClock;
use pacer_ports::Clock;
use serde::Serialize;

use crate::open::VERSION;
use crate::setup::{
    Claude, Here, Record, find_with_its_service, machine, other_on_path, typed_out,
};
use crate::{Failure, print};

const HELP: &str = "\
pacer doctor [--json]: whether everything works. Each line says what is, and what
to type where something is wrong. It repairs nothing itself.

  ok  right
  --  good to know
  !!  something to do
  ??  could not be looked at

Accounts are named by the first eight letters of their ids, as `pacer accounts`
has them. There is no name, address or token in it, so it can go into an issue as
it is.

Exit code 0: all is right. 1: there is something to do. 2: something could not be
looked at.
";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Ok,
    Note,
    /// Something to do.
    Todo,
    /// Could not be looked at.
    Unknown,
}

/// One line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Check {
    /// What it is about, in a word. Several can be about the same.
    pub about: &'static str,
    pub state: State,
    pub text: String,
    /// What to type, a command to a line.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub run: Vec<String>,
    /// For programs, where the text says how many and since when.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub counted: Option<Counted>,
}

/// Lines that are in no answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Counted {
    /// `not_understood` and `uncounted` as in the notes of `pacer usage`, or what is missing
    /// in no answer: `new_number`, or `broken`.
    pub what: &'static str,
    pub lines: u64,
    /// When the first and the last were written, to the quarter of an hour.
    pub since: Moment,
    pub until: Moment,
}

impl Check {
    fn new(about: &'static str, state: State, text: impl Into<String>) -> Self {
        Self {
            about,
            state,
            text: text.into(),
            run: vec![],
            counted: None,
        }
    }

    pub fn ok(about: &'static str, text: impl Into<String>) -> Self {
        Self::new(about, State::Ok, text)
    }

    pub fn note(about: &'static str, text: impl Into<String>) -> Self {
        Self::new(about, State::Note, text)
    }

    pub fn todo(about: &'static str, text: impl Into<String>) -> Self {
        Self::new(about, State::Todo, text)
    }

    pub fn unknown(about: &'static str, text: impl Into<String>) -> Self {
        Self::new(about, State::Unknown, text)
    }

    #[must_use]
    pub fn run(mut self, command: impl Into<String>) -> Self {
        self.run.push(command.into());
        self
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Report<'a> {
    schema_version: u32,
    version: &'a str,
    system: String,
    /// `mac`, `linux`, `wsl` or `container`.
    kind: Option<String>,
    /// The worst of the checks.
    result: State,
    checks: &'a [Check],
    accounts: &'a [limits::Account],
}

pub fn run(words: Vec<OsString>) -> Result<u8, Failure> {
    let mut words = lexopt::Parser::from_args(words);
    let mut json = false;
    let misused = |error: lexopt::Error| {
        Failure::misused(format!(
            "{error}. `pacer doctor --help` says what there is."
        ))
    };
    while let Some(word) = words.next().map_err(misused)? {
        match word {
            Short('h') | Long("help") => return print(HELP),
            Long("json") => json = true,
            other => return Err(misused(other.unexpected())),
        }
    }

    let here = find_with_its_service().or_else(|_| Here::find())?;
    let now = SystemClock.now();
    let record = Record::read(&here.data).unwrap_or_default();
    let claude = Claude::find(&here);
    let mut checks = vec![];
    let store = store::look(&here, &mut checks);
    let pacer = store.as_ref();
    claude::look(&here, &claude, pacer, &mut checks);
    if let Some(pacer) = pacer {
        transcripts::look(pacer, now, &mut checks);
    }
    daemon::look(&here, pacer, record.as_ref(), &mut checks);
    if let Some(pacer) = pacer {
        port::look(pacer, &mut checks);
    }
    updates::look(&here, pacer, now, &mut checks);
    requests::look(&here, &claude, record.as_ref(), &mut checks);
    let accounts = limits::look(pacer, &claude, record.as_ref(), now, &mut checks);
    limits::asked(&here, pacer, now, &mut checks);
    if let Some(pacer) = pacer {
        spare::look(&here, pacer, now, &mut checks);
    }
    alerts::look(&here, pacer, &mut checks);
    time::look(&claude, now, &mut checks);
    if let Some(other) = other_on_path() {
        checks.insert(0, not_in_path(&here, &other));
        by_path(&typed_out(&here.places), &mut checks);
    }

    let machine = machine();
    let result = checks.iter().map(|check| check.state).max();
    let report = Report {
        schema_version: 1,
        version: VERSION,
        system: format!(
            "{} {}",
            machine.os.as_deref().unwrap_or(std::env::consts::OS),
            machine.arch.as_deref().unwrap_or(std::env::consts::ARCH)
        ),
        kind: machine.kind,
        result: result
            .filter(|worst| *worst > State::Note)
            .unwrap_or(State::Ok),
        checks: &checks,
        accounts: &accounts,
    };
    let text = if json {
        let json = serde_json::to_string_pretty(&report);
        json.map_err(|_| Failure::no_answer("The answer could not be written as JSON."))? + "\n"
    } else {
        let mut text = text(&report);
        if here.printed_outside_home() {
            text.push_str(OUTSIDE_HOME);
        }
        text
    };
    print(&text)?;
    Ok(match report.result {
        State::Ok | State::Note => 0,
        State::Todo => 1,
        State::Unknown => 2,
    })
}

fn not_in_path(here: &Here, other: &Path) -> Check {
    Check::note(
        "program",
        format!(
            "`pacer` is another program here, {}. This one is started by its path, {}.",
            here.short(other),
            typed_out(&here.places)
        ),
    )
}

/// What is to be typed would go to the other program.
fn by_path(own: &str, checks: &mut [Check]) {
    for command in checks.iter_mut().flat_map(|check| &mut check.run) {
        // systemd's unit has the same name, and stays it.
        if command.starts_with("systemctl") || command.starts_with("journalctl") {
            continue;
        }
        let words = command.split(' ');
        let words = words.map(|word| if word == "pacer" { own } else { word });
        *command = words.collect::<Vec<_>>().join(" ");
    }
}

/// Whoever has to act on a path needs all of it; whoever pastes this somewhere may not want
/// to share it.
const OUTSIDE_HOME: &str = "Paths outside your home folder are written in full, so that you can act on them: \
read them before you paste this into an issue.\n";

const WIDTH: usize = 80;
/// Before the text of a check.
const INDENT: usize = 16;

fn text(report: &Report) -> String {
    let within = match report.kind.as_deref() {
        Some("container") => ", in a container",
        Some("wsl") => ", in WSL",
        _ => "",
    };
    let mut out = format!("pacer {} on {}{within}\n\n", report.version, report.system);
    let mut last = "";
    for check in report.checks {
        let mark = match check.state {
            State::Ok => "ok",
            State::Note => "--",
            State::Todo => "!!",
            State::Unknown => "??",
        };
        let about = if check.about == last { "" } else { check.about };
        last = check.about;
        let mut start = format!("{mark}  {about:12}");
        for line in wrapped(&check.text, WIDTH - INDENT) {
            let _ = writeln!(out, "{start}{line}");
            start = " ".repeat(INDENT);
        }
        for command in &check.run {
            let _ = writeln!(out, "{start}> {command}");
        }
    }
    let count = |state| report.checks.iter().filter(|it| it.state == state).count();
    let end = match (count(State::Todo), count(State::Unknown)) {
        (0, 0) => "Everything works.".to_owned(),
        (1, 0) => "One thing to do.".to_owned(),
        (todo, 0) => format!("{todo} things to do."),
        _ => "Not everything could be looked at.".to_owned(),
    };
    let _ = writeln!(out, "\n{end}");
    out
}

pub fn wrapped(text: &str, width: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    for word in text.split(' ') {
        let line = lines.last_mut();
        match line {
            Some(line) if line.is_empty() => line.push_str(word),
            Some(line) if line.chars().count() + 1 + word.chars().count() <= width => {
                line.push(' ');
                line.push_str(word);
            }
            _ => lines.push(word.to_owned()),
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_goes_to_this_program_where_pacer_is_another() {
        let check = Check::todo("plugin", "It is off.")
            .run("CLAUDE_CONFIG_DIR= pacer setup")
            .run("claude update && pacer setup")
            .run("systemctl --user restart pacer")
            .run("journalctl --user -u pacer -n 20")
            .run("ln -s ~/acme/pacer ~/.local/bin/pacer");
        let mut checks = [check];
        by_path("~/acme/pacer", &mut checks);
        assert_eq!(
            checks[0].run,
            [
                "CLAUDE_CONFIG_DIR= ~/acme/pacer setup",
                "claude update && ~/acme/pacer setup",
                "systemctl --user restart pacer",
                "journalctl --user -u pacer -n 20",
                "ln -s ~/acme/pacer ~/.local/bin/pacer",
            ]
        );
    }

    #[test]
    fn a_report_is_read_from_top_to_bottom() {
        let checks = [
            Check::ok("store", "It is there."),
            Check::note("store", "word ".repeat(20).trim_end()),
            Check::todo("daemon", "It is not running.").run("systemctl --user restart pacer"),
        ];
        let report = Report {
            schema_version: 1,
            version: "1.2.3",
            system: "acme 1 x86_64".into(),
            kind: Some("container".into()),
            result: State::Todo,
            checks: &checks,
            accounts: &[],
        };
        let shown = text(&report);
        let words = |count| ["word"; 20][..count].join(" ");
        assert_eq!(
            shown,
            format!(
                "pacer 1.2.3 on acme 1 x86_64, in a container\n\n\
                 ok  store       It is there.\n\
                 --              {}\n                {}\n\
                 !!  daemon      It is not running.\n                \
                 > systemctl --user restart pacer\n\n\
                 One thing to do.\n",
                words(13),
                words(7)
            )
        );
        assert!(shown.lines().all(|line| line.chars().count() <= WIDTH));
        assert!(HELP.lines().all(|line| line.chars().count() <= WIDTH + 1));
    }
}
