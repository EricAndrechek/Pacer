//! That the last look for new prices came to nothing, for `pacer online`: without it the
//! command says that they are on, and only the daemon's log knows that no server was reached.

use std::fs;
use std::path::{Path, PathBuf};

use pacer_domain::UtcMs;
use serde::{Deserialize, Serialize};

use super::ago;

/// Gone with the first answer.
const FILE: &str = "prices-trouble.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unanswered {
    at: i64,
    /// What came of it, as a sentence goes on.
    what: String,
}

fn file(data: &Path) -> PathBuf {
    data.join(FILE)
}

impl Unanswered {
    pub fn read(data: &Path) -> Option<Self> {
        serde_json::from_slice(&fs::read(file(data)).ok()?).ok()
    }

    pub fn sentence(&self, now: UtcMs) -> String {
        format!("Last looked {}: {}", ago(now.0 - self.at), self.what)
    }
}

/// `what` came of a look, or an answer.
pub fn note(data: &Path, at: UtcMs, what: Option<&str>) {
    let Some(what) = what else {
        let _ = fs::remove_file(file(data));
        return;
    };
    let unanswered = Unanswered {
        at: at.0,
        what: what.to_owned(),
    };
    if let Ok(text) = serde_json::to_vec(&unanswered) {
        // For its owner alone, like what else is in the folder.
        let _ = pacer_platform_native::files::put(&file(data), &text, 0o600);
    }
}
