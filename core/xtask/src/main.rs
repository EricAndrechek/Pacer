//! `cargo xtask check`: the walls between the crates, and around the whole, that the
//! compiler cannot see. Run by CI (`.github/workflows/core.yml`) and before every push.

mod edges;
mod licences;
mod network;
mod words;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let (command, window) = match words.as_slice() {
        [command @ ("check" | "licences")] => (*command, false),
        [command @ ("check" | "licences"), "window"] => (*command, true),
        _ => {
            eprintln!(
                "usage: cargo xtask check [window] | cargo xtask licences [window]\n\
                 (window: the tray icon and window, a workspace of its own in crates/window)"
            );
            return ExitCode::from(2);
        }
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(PathBuf::from)
        .unwrap_or_default();
    let release = if window {
        &licences::WINDOW
    } else {
        &licences::ENGINE
    };
    if command == "licences" {
        return match licences::write(&root, release) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("error: {error}");
                ExitCode::FAILURE
            }
        };
    }
    // The window's check builds nothing of the engine's, and the engine's nothing of the
    // window's: each CI job downloads only its own crates.
    let problems = if window {
        edges::check_window(&root).and_then(|mut problems| {
            problems.extend(network::check_window(&root)?);
            problems.extend(licences::check(&root, release)?);
            Ok(problems)
        })
    } else {
        edges::check(&root).and_then(|mut problems| {
            problems.extend(words::check(&root).map_err(|error| error.to_string())?);
            problems.extend(network::check(&root)?);
            problems.extend(licences::check(&root, release)?);
            Ok(problems)
        })
    };
    let what = if window {
        "the window's crate edges, lints, network code and licences: fine"
    } else {
        "crate edges, lints, provider words, network code and licences: fine"
    };
    match problems {
        Ok(problems) if problems.is_empty() => {
            println!("{what}");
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
