//! The command line. Each command says what it needs, the engine takes that in,
//! and the store answers; nothing has to be running.
//!
//! Exit codes are those of `docs/gate.md` where they mean the same: 1 is a command
//! that makes no sense, 2 that Pacer could not answer. Errors go to stderr, in one
//! sentence.

mod args;
mod clock;
mod daemon;
mod doctor;
mod gate;
mod missing;
mod online;
mod open;
mod prices;
mod progress;
mod safe;
mod setup;
mod span;
mod update;
mod usage;

use std::io::{self, ErrorKind, Write};
use std::process::ExitCode;

use args::Command;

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
    let done = args::read(lexopt::Parser::from_env()).and_then(run);
    match done {
        Ok(code) => ExitCode::from(code),
        Err(failure) => {
            // Nobody is left to tell when this fails too.
            let _ = writeln!(
                io::stderr(),
                "pacer: {}",
                safe::for_terminal(&failure.message)
            );
            ExitCode::from(failure.code)
        }
    }
}

fn run(command: Command) -> Result<u8, Failure> {
    if let Command::Usage(_) | Command::Gate(..) = command {
        update::after_an_update();
    }
    match command {
        // These end in more ways than two, and say why themselves.
        Command::Gate(task, words) => Ok(gate::run(task, words)),
        Command::Setup(words) => setup::run(words),
        Command::Doctor(words) => doctor::run(words),
        Command::Help(text) => print(text),
        Command::Version => print(concat!("pacer ", env!("CARGO_PKG_VERSION"), "\n")),
        Command::Usage(asked) => print(&usage::run(&asked)?),
        Command::Daemon(asked) => daemon::run(&asked).map(|()| 0),
        Command::Update(words) => print(&update::run(words)?),
        Command::Online(words) => print(&online::run(words)?),
    }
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
