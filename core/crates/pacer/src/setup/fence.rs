//! Keeps a build for trying things out away from the settings of whoever is working on
//! it. Their Claude Code would run whatever such a build puts there.

use std::env;
use std::path::{Path, PathBuf};

use super::service::on_path;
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
        None if cfg!(debug_assertions) => Err(Failure::no_answer(format!(
            "This is a build for development. It changes settings only below the folder that \
             {ONLY_IN} names."
        ))),
        None => Ok(()),
    }
}

/// Whether services may be started. systemd only looks in folders of its own, which are not
/// below that one. launchd takes a file from anywhere, and would start it beside the programs
/// of whoever tries a build out: so there it has to be a `launchctl` of that folder's, too.
pub fn may_start_services() -> bool {
    let is_kept = env::var_os(ONLY_IN).is_some_and(|folder| !folder.is_empty());
    let is_of_folder = || on_path("launchctl").is_some_and(|it| check(&it).is_ok());
    !cfg!(target_os = "macos") || !is_kept || is_of_folder()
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
