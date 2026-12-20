//! `cargo xtask check`: the walls between the crates, and around the whole, that the
//! compiler cannot see. Run by CI (`.github/workflows/core.yml`) and before every push.

mod edges;
mod licences;
mod network;
mod words;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn main() -> ExitCode {
    let command = std::env::args().nth(1);
    if !matches!(command.as_deref(), Some("check" | "licences")) {
        eprintln!("usage: cargo xtask check | cargo xtask licences");
        return ExitCode::from(2);
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(PathBuf::from)
        .unwrap_or_default();
    if command.as_deref() == Some("licences") {
        return match licences::write(&root) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("error: {error}");
                ExitCode::FAILURE
            }
        };
    }
    let problems = edges::check(&root).and_then(|mut problems| {
        problems.extend(words::check(&root).map_err(|error| error.to_string())?);
        problems.extend(network::check(&root)?);
        problems.extend(licences::check(&root)?);
        Ok(problems)
    });
    match problems {
        Ok(problems) if problems.is_empty() => {
            println!("crate edges, lints, provider words, network code and licences: fine");
            ExitCode::SUCCESS
        }
        Ok(problems) => {
            problems
                .iter()
                .for_each(|problem| eprintln!("error: {problem}"));
            ExitCode::FAILURE
        }
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
