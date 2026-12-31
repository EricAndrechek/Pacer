//! The command line. Each command says what it needs, the engine takes that in,
//! and the store answers; nothing has to be running.
//!
//! Exit codes are those of `docs/gate.md` where they mean the same: 1 is a command
//! that makes no sense, 2 that Pacer could not answer. Errors go to stderr, in one
//! sentence.

mod allocator;
mod args;
mod clock;
mod config;
mod daemon;
mod doctor;
mod foresight;
mod gate;
mod import;
mod imported;
mod live;
mod memory;
mod missing;
mod nets;
mod online;
mod open;
mod parts;
mod prices;
mod progress;
mod projects;
mod replay;
#[cfg(feature = "online")]
mod reports;
#[cfg(not(feature = "online"))]
#[path = "reports/absent.rs"]
mod reports;
mod safe;
mod sessions;
mod settings_file;
mod setup;
mod span;
mod spend_forecast;
mod tokens;
mod turns;
mod update;
mod usage;

use std::io::{self, ErrorKind, Write};
use std::process::ExitCode;

use args::Command;
use gate::Task;

/// The licence notices of everything built in, made by `cargo xtask licences` and checked by
/// `cargo xtask check`.
const LICENSES: &str = include_str!("../../../licenses.txt");

/// The exit code of a command that makes no sense. The service of `pacer setup` is told not
/// to start Pacer again after it: it would end the same way each time.
pub const MAKES_NO_SENSE: u8 = 1;

/// Why a command did not answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    code: u8,
    message: String,
}

impl Failure {
    pub fn message(&self) -> &str {
        &self.message
    }

    /// The line that a command ends with.
    fn said(&self) -> String {
        format!("pacer: {}", safe::for_terminal(&self.message))
    }

    /// The command makes no sense, so trying again is pointless.
    pub fn misused(message: impl Into<String>) -> Self {
        Self {
            code: MAKES_NO_SENSE,
            message: message.into(),
        }
    }

    /// The command is fine, and there is no answer now.
    pub fn no_answer(message: impl Into<String>) -> Self {
        Self {
            code: 2,
            message: message.into(),
        }
    }
}

fn main() -> ExitCode {
    allocator::prepare();
    reports::begin();
    let done = args::read(lexopt::Parser::from_env()).and_then(run);
    let code = done.unwrap_or_else(|failure| {
        // Nobody is left to tell when this fails too.
        let _ = writeln!(io::stderr(), "{}", failure.said());
        failure.code
    });
    reports::end(code);
    ExitCode::from(code)
}

fn run(command: Command) -> Result<u8, Failure> {
    reports::trial_panic("command");
    if let Command::Usage(_) | Command::Gate(..) | Command::Nothing = command {
        update::after_an_update();
    }
    match command {
        // These end in more ways than two, and say why themselves.
        Command::Gate(task, words) => Ok(gate::run(task, words)),
        Command::Mode(words) => gate::mode(&words),
        Command::Feedback(words) => gate::feedback(&words),
        // As 0.9 did, and where there is nothing to report yet, what else there is.
        Command::Nothing => match open::locations() {
            Ok(here) if open::Pacer::has_store(&here.data) => Ok(gate::run(Task::Report, vec![])),
            _ => print(args::HELP),
        },
        Command::Sessions(asked) => print(&sessions::run(&asked)?),
        Command::Setup(words) => setup::run(words),
        Command::Doctor(words) => doctor::run(words),
        Command::Help(text) => print(text),
        Command::Version => print(&version()),
        Command::Usage(asked) => print(&usage::run(&asked)?),
        Command::Daemon(asked) => daemon::run(&asked),
        Command::Update(words) => print(&update::run(words)?),
        Command::Online(words) => print(&online::run(words)?),
        Command::Tokens(words) => print(&tokens::run(words)?),
        Command::Projects(words) => print(&projects::run(words)?),
        Command::Config(words) => print(&config::run(words)?),
        Command::Telemetry(words) => print(&reports::run(words)?),
        Command::Import(words) => imported::run(words),
        Command::Licenses => print(LICENSES),
        Command::ForecastReplay(words) => print(&replay::run(words)?),
    }
}

/// On the first line nothing else: that is what others read of it.
fn version() -> String {
    let build = open::build().map(|build| format!("build {build}\n"));
    format!("pacer {}\n{}", open::VERSION, build.unwrap_or_default())
}

fn print(text: &str) -> Result<u8, Failure> {
    let mut out = io::stdout().lock();
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        // `pacer usage | head` has what it wanted.
        Err(error) if error.kind() == ErrorKind::BrokenPipe => Ok(0),
        Err(_) => Err(Failure::no_answer("The answer could not be written out.")),
        Ok(()) => Ok(0),
    }
}
