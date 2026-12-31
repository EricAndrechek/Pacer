//! What was asked for, from the words of a command line.

use std::ffi::OsString;
use std::path::PathBuf;

use lexopt::prelude::{Long, Short, Value, ValueExt};
use pacer_ports::Dim;

use crate::Failure;
use crate::gate::Task;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Help(&'static str),
    Version,
    /// With the words that it reads itself.
    Setup(Vec<OsString>),
    Doctor(Vec<OsString>),
    Usage(UsageArgs),
    /// One of the commands around `pacer gate`, which read the rest themselves.
    Gate(Task, Vec<OsString>),
    /// These two as well.
    Mode(Vec<OsString>),
    Feedback(Vec<OsString>),
    Sessions(SessionsArgs),
    /// Nothing at all was typed.
    Nothing,
    Daemon(DaemonArgs),
    /// Reads the rest itself.
    Update(Vec<OsString>),
    Online(Vec<OsString>),
    Tokens(Vec<OsString>),
    Projects(Vec<OsString>),
    Config(Vec<OsString>),
    Telemetry(Vec<OsString>),
    Import(Vec<OsString>),
    /// Prints the licences of what is built into the program.
    Licenses,
    /// For whoever works on the forecasts, and so in no help.
    ForecastReplay(Vec<OsString>),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DaemonArgs {
    /// At a low priority, with a log of its own.
    pub in_background: bool,
    /// For as long as whoever started it is there.
    pub while_stdin_open: bool,
    /// Where the widgets of the Mac app find what they draw.
    pub widget_file: Option<PathBuf>,
}

/// [`DaemonArgs::in_background`], as it is typed.
pub const IN_BACKGROUND: &str = "in-background";

/// `pacer sessions`
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionsArgs {
    /// The start of its id.
    pub account: Option<String>,
}

/// `pacer usage`, as it was typed. Dates are read later, when it is known what day
/// it is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsageArgs {
    pub when: Option<String>,
    pub since: Option<String>,
    pub until: Option<String>,
    pub by: Vec<By>,
    pub only: Vec<(Dim, String)>,
    pub top: Option<usize>,
    pub json: bool,
}

/// What one line of the answer is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum By {
    Day,
    Month,
    Of(Dim),
}

const WORDS: [(&str, By); 7] = [
    ("day", By::Day),
    ("month", By::Month),
    ("model", By::Of(Dim::Model)),
    ("project", By::Of(Dim::Project)),
    ("session", By::Of(Dim::Session)),
    ("account", By::Of(Dim::Account)),
    ("provider", By::Of(Dim::Provider)),
];

impl By {
    pub fn word(self) -> &'static str {
        let known = WORDS.iter().find(|(_, by)| *by == self);
        known.map_or("", |(word, _)| word)
    }

    fn named(word: &str) -> Option<Self> {
        let word = word.trim();
        let word = word.strip_suffix('s').unwrap_or(word);
        let known = WORDS.iter().find(|(known, _)| *known == word);
        known.map(|(_, by)| *by)
    }

    pub fn is_time(self) -> bool {
        matches!(self, Self::Day | Self::Month)
    }
}

pub const HELP: &str = "\
pacer keeps track of what coding agents use.

  pacer setup     connects Pacer to Claude Code, after showing what it changes
  pacer doctor    whether everything works, and what to do if not
  pacer usage     tokens and cost, by day, month, model, project and more
  pacer projects  the projects, and which of them are one
  pacer gate      whether there is room to go on before a rate limit; stops work
                  in time
  pacer status    the last answer of `pacer gate`, for many readers at once
  pacer wait      sleeps until there is room again
  pacer report    every limit, how full it is and when it resets
  pacer accounts  the same by login
  pacer sessions  the sessions of the last hour: their login, project and branch
  pacer safecap   at how many percent each limit makes work stop
  pacer json      the limits, for programs
  pacer mode      whether agents in a session see how much of a limit is used
  pacer daemon    reads what is new as it comes, and answers other programs
  pacer online    what the daemon asks servers for, and whether it does
  pacer tokens    the tokens of logins that it asks for limits with
  pacer telemetry what it tells Pacer's makers, and whether it does
  pacer config    everything that can be set: budgets, alerts, collections
  pacer feedback  tells Pacer's makers what is wrong with it
  pacer update    looks for a newer version and installs it
  pacer import    takes in what the Mac app kept before it used this program
  pacer licenses  the licences of what is built into this program
  pacer --help    this; `pacer usage --help` says more about a command
  pacer --version
  pacer           alone is `pacer report`, once there is something to report

It reads what Claude Code leaves on this computer and keeps it in a store of its
own. Nothing has to be running. Only the daemon uses the network by itself:
`pacer online`, `pacer telemetry` and `pacer update --automatic` say for what.
PACER_DATA_DIR names another folder for the store.
";

const USAGE_HELP: &str = "\
pacer usage [WHEN] [options]: tokens and cost. Without options, the last 7 days.

WHEN is one of
  today, yesterday, all
  7d                 the last 7 days, today included; any number will do
  2026-12-18         one day
  2026-12            one month
or, in the same words,
  --since WHEN       from its first day on
  --until WHEN       to its last day, that day included

  --by WHAT          one line for each day, month, model, project, session,
                     account or provider. Two, as in `--by day,model`, show the
                     second within the first. Day, if not given. By month, all
                     months are shown unless WHEN says otherwise.

  --model NAME       only this; also --project, --session, --account and
                     --provider. A part of the name will do, and several of one
                     kind add up.

  --top N            the N largest of each group; the others are added up in one
                     line. 20, if not given.
  --json             for programs, with every line. The fields are described in
  https://github.com/EricAndrechek/Pacer/blob/main/core/docs/usage-json.md

Days are days in your time zone. Costs are what the tokens cost at the prices of
the day for whoever pays by the token; a subscription costs what it costs.
";

const DAEMON_HELP: &str = "\
pacer daemon [options]: reads what is new as it comes, and answers other
programs, until it is stopped. Every other command works without it.

It answers at the socket pacer.sock in Pacer's data folder, which only you can
use, and at a port for other programs while `pacer config set api.port on` is
set. The questions are described in
https://github.com/EricAndrechek/Pacer/blob/main/core/docs/api.md

It ends when another version was put in its place, so that its service starts
that one. `pacer update --help` says when it looks for one itself.

How Pacer.app starts it, as nothing else there can say so:
  --in-background    what it says goes to daemon.log in Pacer's data folder, and
                     on a Mac it makes way for what you work with
  --while-stdin-open ends when its input does, which is when whoever started it
                     has ended, however that came
  --widget-file FILE keeps in FILE what the widgets draw, as they can open
                     nothing else of Pacer's. ~/ is your home folder
";

const LICENSES_HELP: &str = "\
pacer licenses: the licences of the Rust crates, the standard library and the
libraries that are built into this program, which ask that their notice goes
with every copy. They are in the program itself, so that every copy has them,
however it was installed.
";

const SESSIONS_HELP: &str = "\
pacer sessions: the sessions that were used in the last hour, the last one
first. Each line has: active (within the last five minutes) or recent, the
login that it uses, its project with the branch that is checked out there now,
its model, the project's folder and where its repository comes from.

  --account ID       only this login's; the start of its id will do
";

pub fn read(mut words: lexopt::Parser) -> Result<Command, Failure> {
    match words.next().map_err(misused)? {
        None => Ok(Command::Nothing),
        Some(Short('h') | Long("help")) => Ok(Command::Help(HELP)),
        Some(Short('V') | Long("version")) => Ok(Command::Version),
        Some(Value(word)) => match word.to_str() {
            Some("usage") => usage(words),
            Some("daemon") => daemon(words),
            Some("update") => Ok(Command::Update(rest(words)?)),
            Some("setup") => Ok(Command::Setup(rest(words)?)),
            Some("doctor") => Ok(Command::Doctor(rest(words)?)),
            Some("online") => Ok(Command::Online(rest(words)?)),
            Some("tokens") => Ok(Command::Tokens(rest(words)?)),
            Some("projects") => Ok(Command::Projects(rest(words)?)),
            Some("config") => Ok(Command::Config(rest(words)?)),
            Some("telemetry") => Ok(Command::Telemetry(rest(words)?)),
            Some("mode") => Ok(Command::Mode(rest(words)?)),
            Some("feedback") => Ok(Command::Feedback(rest(words)?)),
            Some("sessions") => sessions(words),
            // Of 0.9, whose skill named it.
            Some("plugin") => Err(Failure::misused(
                "There is no `pacer plugin` any more. `pacer setup --agents` adds the plugin that \
                 pauses agents at a limit, after showing what it changes, and `pacer doctor` says \
                 whether it works.",
            )),
            Some("import") => Ok(Command::Import(rest(words)?)),
            Some("licenses") => licenses(words),
            Some("forecast-replay") => Ok(Command::ForecastReplay(rest(words)?)),
            Some("help") => Ok(Command::Help(HELP)),
            Some("version") => Ok(Command::Version),
            Some(word) if let Some(task) = Task::named(word) => {
                Ok(Command::Gate(task, rest(words)?))
            }
            _ => Err(Failure::misused(format!(
                "There is no command “{}”. `pacer --help` lists them.",
                word.to_string_lossy()
            ))),
        },
        Some(other) => Err(misused(other.unexpected())),
    }
}

fn rest(mut words: lexopt::Parser) -> Result<Vec<OsString>, Failure> {
    Ok(words.raw_args().map_err(misused)?.collect())
}

fn daemon(mut words: lexopt::Parser) -> Result<Command, Failure> {
    let mut asked = DaemonArgs::default();
    while let Some(word) = words.next().map_err(misused)? {
        match word {
            Short('h') | Long("help") => return Ok(Command::Help(DAEMON_HELP)),
            Long(IN_BACKGROUND) => asked.in_background = true,
            Long("while-stdin-open") => asked.while_stdin_open = true,
            Long("widget-file") => {
                asked.widget_file = Some(words.value().map_err(misused)?.into());
            }
            other => return Err(misused(other.unexpected())),
        }
    }
    Ok(Command::Daemon(asked))
}

fn licenses(mut words: lexopt::Parser) -> Result<Command, Failure> {
    match words.next().map_err(misused)? {
        None => Ok(Command::Licenses),
        Some(Short('h') | Long("help")) => Ok(Command::Help(LICENSES_HELP)),
        Some(other) => Err(misused(other.unexpected())),
    }
}

fn sessions(mut words: lexopt::Parser) -> Result<Command, Failure> {
    let mut asked = SessionsArgs::default();
    while let Some(word) = words.next().map_err(misused)? {
        match word {
            Short('h') | Long("help") => return Ok(Command::Help(SESSIONS_HELP)),
            Long("account") => once(&mut asked.account, "--account", words.value())?,
            other => return Err(misused(other.unexpected())),
        }
    }
    Ok(Command::Sessions(asked))
}

fn usage(mut words: lexopt::Parser) -> Result<Command, Failure> {
    let mut asked = UsageArgs::default();
    while let Some(word) = words.next().map_err(misused)? {
        match word {
            Short('h') | Long("help") => return Ok(Command::Help(USAGE_HELP)),
            Long("json") => asked.json = true,
            Long("since") => once(&mut asked.since, "--since", words.value())?,
            Long("until") => once(&mut asked.until, "--until", words.value())?,
            Long("by") => {
                let list = text("--by", words.value())?;
                for word in list.split(',') {
                    asked.by.push(By::named(word).ok_or_else(|| {
                        let known: Vec<_> = WORDS.iter().map(|(word, _)| *word).collect();
                        Failure::misused(format!("--by takes {}, not “{word}”.", known.join(", ")))
                    })?);
                }
            }
            Long("top") => {
                let number = text("--top", words.value())?;
                let number = number.parse().ok().filter(|number| *number > 0);
                asked.top = Some(number.ok_or_else(|| {
                    Failure::misused("--top takes a number of lines, 1 or more.")
                })?);
            }
            Long(name) => {
                let dim = WORDS.iter().find_map(|(word, by)| match by {
                    By::Of(dim) if *word == name => Some((*word, *dim)),
                    _ => None,
                });
                let Some((name, dim)) = dim else {
                    return Err(misused(Long(name).unexpected()));
                };
                asked
                    .only
                    .push((dim, text(&format!("--{name}"), words.value())?));
            }
            Value(when) if asked.when.is_none() => {
                asked.when = Some(when.string().map_err(misused)?)
            }
            other => return Err(misused(other.unexpected())),
        }
    }
    check(&asked)?;
    Ok(Command::Usage(asked))
}

fn check(asked: &UsageArgs) -> Result<(), Failure> {
    let times = asked.by.iter().filter(|by| by.is_time()).count();
    let twice = matches!(asked.by[..], [a, b] if a == b);
    if asked.by.len() > 2 || times > 1 || twice {
        return Err(Failure::misused(
            "--by takes one thing, or two different ones of which one is day or month at most.",
        ));
    }
    if asked.when.is_some() && (asked.since.is_some() || asked.until.is_some()) {
        return Err(Failure::misused(
            "Say when either in one word or with --since and --until, not both.",
        ));
    }
    if asked.json && asked.top.is_some() {
        return Err(Failure::misused(
            "--top is for the table; --json always has every line.",
        ));
    }
    Ok(())
}

fn once(
    slot: &mut Option<String>,
    name: &str,
    value: Result<OsString, lexopt::Error>,
) -> Result<(), Failure> {
    if slot.is_some() {
        return Err(Failure::misused(format!("{name} is there twice.")));
    }
    *slot = Some(text(name, value)?);
    Ok(())
}

fn text(name: &str, value: Result<OsString, lexopt::Error>) -> Result<String, Failure> {
    let value = value.and_then(ValueExt::string).map_err(misused)?;
    if value.trim().is_empty() {
        return Err(Failure::misused(format!("{name} needs a value.")));
    }
    Ok(value)
}

/// The parser's own words are plain enough, and name only what was typed.
pub fn misused(error: lexopt::Error) -> Failure {
    Failure::misused(format!("{error}. `pacer --help` says what there is."))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Result<Command, Failure> {
        read(lexopt::Parser::from_args(line.split_whitespace()))
    }

    fn asked(line: &str) -> UsageArgs {
        match parse(line) {
            Ok(Command::Usage(asked)) => asked,
            other => panic!("{line}: {other:?}"),
        }
    }

    #[test]
    fn a_question_is_read() {
        assert_eq!(asked("usage"), UsageArgs::default());
        assert_eq!(
            asked("usage 7d --by day,model --model opus --model=sonnet --project acme --json"),
            UsageArgs {
                when: Some("7d".into()),
                by: vec![By::Day, By::Of(Dim::Model)],
                only: vec![
                    (Dim::Model, "opus".into()),
                    (Dim::Model, "sonnet".into()),
                    (Dim::Project, "acme".into()),
                ],
                json: true,
                ..UsageArgs::default()
            }
        );
        assert_eq!(asked("usage --by projects").by, [By::Of(Dim::Project)]);
        let dates = asked("usage --since 2026-12-01 --until yesterday --top 5");
        assert_eq!(dates.since.as_deref(), Some("2026-12-01"));
        assert_eq!(dates.until.as_deref(), Some("yesterday"));
        assert_eq!(dates.top, Some(5));
    }

    #[test]
    fn the_licences_are_asked_for_by_name_and_with_no_words() {
        assert_eq!(parse("licenses"), Ok(Command::Licenses));
        assert_eq!(parse("licenses --help"), Ok(Command::Help(LICENSES_HELP)));
        assert!(parse("licenses now").is_err());
        assert!(LICENSES_HELP.lines().all(|line| line.chars().count() <= 80));
    }

    #[test]
    fn the_forecast_replay_is_there_for_those_who_know_and_in_no_help() {
        assert_eq!(
            parse("forecast-replay --from 2026-11-01"),
            Ok(Command::ForecastReplay(vec![
                "--from".into(),
                "2026-11-01".into()
            ]))
        );
        for help in [HELP, USAGE_HELP, DAEMON_HELP, SESSIONS_HELP, LICENSES_HELP] {
            assert!(!help.contains("forecast"), "{help}");
        }
    }

    #[test]
    fn a_daemon_is_told_how_the_app_starts_it() {
        assert_eq!(parse("daemon"), Ok(Command::Daemon(DaemonArgs::default())));
        assert_eq!(
            parse("daemon --in-background --while-stdin-open --widget-file w"),
            Ok(Command::Daemon(DaemonArgs {
                in_background: true,
                while_stdin_open: true,
                widget_file: Some("w".into()),
            }))
        );
    }

    #[test]
    fn what_makes_no_sense_is_said_with_exit_code_1() {
        for line in [
            "usages",
            "--frob",
            "usage --frob",
            "usage --day x",
            "usage today yesterday",
            "usage today --since 7d",
            "usage --since 1d --since 2d",
            "usage --by week",
            "usage --by day,month",
            "usage --by model,model",
            "usage --by day,model,project",
            "usage --by",
            "usage --model=",
            "usage --top 0",
            "usage --top many",
            "usage --top 5 --json",
            "usage --json=yes",
            "sessions now",
            "sessions --account",
            "plugin status",
            "daemon now",
            "daemon --port 7223",
            "daemon --widget-file",
        ] {
            let failure = parse(line).expect_err(line);
            assert_eq!(failure.code, 1, "{line}");
            assert!(failure.message.ends_with('.'), "{}", failure.message);
        }
    }

    #[test]
    fn help_and_version() {
        assert_eq!(parse(""), Ok(Command::Nothing));
        assert_eq!(parse("--help"), Ok(Command::Help(HELP)));
        assert_eq!(parse("sessions -h"), Ok(Command::Help(SESSIONS_HELP)));
        assert_eq!(parse("usage 7d --help"), Ok(Command::Help(USAGE_HELP)));
        assert_eq!(parse("-V"), Ok(Command::Version));
        assert_eq!(parse("daemon -h"), Ok(Command::Help(DAEMON_HELP)));
        for line in [HELP, USAGE_HELP, DAEMON_HELP, SESSIONS_HELP]
            .into_iter()
            .flat_map(str::lines)
        {
            assert!(line.chars().count() <= 80, "{line}");
        }
    }

    #[test]
    fn help_names_no_file_that_is_only_in_the_source() {
        for help in [HELP, USAGE_HELP, DAEMON_HELP] {
            for line in help.lines().filter(|line| line.contains("core/docs/")) {
                assert!(line.trim_start().starts_with("https://"), "{line}");
            }
        }
    }
}
