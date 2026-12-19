//! Keeps a build for trying things out away from the settings of whoever is working on
//! it. Their Claude Code would run whatever such a build puts there.

use std::env;
use std::path::{Path, PathBuf};

use crate::Failure;

/// Names the folder below which such a build may change settings and services.
const ONLY_IN: &str = "PACER_SETUP_ONLY_IN";

pub fn check(path: &Path) -> Result<(), Failure> {
    let only_in = env::var_os(ONLY_IN).filter(|folder| !folder.is_empty());
    match only_in {
        // Through no link and no `..`: what is meant is where it really is.
        Some(folder) => match Path::new(&folder).canonicalize() {
            Ok(folder) if real(path).starts_with(&folder) => Ok(()),
            _ => Err(Failure::no_answer(format!(
                "{} is not below {ONLY_IN}, so it stays as it is.",
                path.display()
            ))),
        },
        None if cfg!(target_os = "macos") => Err(Failure::no_answer(
            "On a Mac, the Pacer app sets itself up. This command is for Linux.",
        )),
        None if cfg!(debug_assertions) => Err(Failure::no_answer(format!(
            "This is a build for development. It changes settings only below the folder that \
             {ONLY_IN} names."
        ))),
        None => Ok(()),
    }
}

/// The path without links, as far as it is there.
fn real(path: &Path) -> PathBuf {
    for there in path.ancestors() {
        if let Ok(found) = there.canonicalize() {
            let rest = path.strip_prefix(there).unwrap_or(Path::new(""));
            return found.join(rest);
        }
    }
    path.to_owned()
}
