//! `cargo xtask check`: the walls between the crates, and around the whole, that the
//! compiler cannot see. Run by CI (`.github/workflows/core.yml`) and before every push.

mod edges;
mod network;
mod words;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn main() -> ExitCode {
    if std::env::args().nth(1).as_deref() != Some("check") {
        eprintln!("usage: cargo xtask check");
        return ExitCode::from(2);
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(PathBuf::from)
        .unwrap_or_default();
    let problems = edges::check(&root).and_then(|mut problems| {
        problems.extend(words::check(&root).map_err(|error| error.to_string())?);
        problems.extend(network::check(&root)?);
        Ok(problems)
    });
    match problems {
        Ok(problems) if problems.is_empty() => {
            println!("crate edges, lints, provider words and network code: fine");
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
