//! The command line. Each command says what it needs, the engine takes that in,
//! and the store answers; nothing has to be running.
//!
//! Exit codes are those of `docs/gate.md` where they mean the same: 1 is a command
//! that makes no sense, 2 that Pacer could not answer. Errors go to stderr, in one
//! sentence.

mod args;
mod daemon;
mod open;
mod progress;
mod span;
mod usage;

use std::io::{self, ErrorKind, Write};
use std::process::ExitCode;

use args::Command;

/// Why a command did not answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    code: u8,
    message: String,
}

impl Failure {
    /// The command makes no sense, so trying again is pointless.
    pub fn misused(message: impl Into<String>) -> Self {
        Self {
            code: 1,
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
    let done = args::read(lexopt::Parser::from_env()).and_then(|command| match command {
        Command::Help(text) => print(text),
        Command::Version => print(concat!("pacer ", env!("CARGO_PKG_VERSION"), "\n")),
        Command::Usage(asked) => print(&usage::run(&asked)?),
        Command::Daemon(asked) => daemon::run(&asked),
    });
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => {
            // Nobody is left to tell when this fails too.
            let _ = writeln!(io::stderr(), "pacer: {}", failure.message);
            ExitCode::from(failure.code)
        }
    }
}

fn print(text: &str) -> Result<(), Failure> {
    let mut out = io::stdout().lock();
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        // `pacer usage | head` has what it wanted.
        Err(error) if error.kind() == ErrorKind::BrokenPipe => Ok(()),
        Err(_) => Err(Failure::no_answer("The answer could not be written out.")),
        Ok(()) => Ok(()),
    }
}
