//! What the daemon writes down of its last looks for a newer version, so that `pacer doctor`
//! can say that updates fail without asking the network anything itself.

use std::fs;
use std::path::{Path, PathBuf};

use pacer_domain::UtcMs;
use pacer_update::{NetworkError, UpdateError};
use serde::{Deserialize, Serialize};

const FILE: &str = "update-trouble.json";

/// One failure is a network that was not there. Two in a row, or one that was refused, are
/// something to say.
const FAILURES_TO_SAY: u32 = 2;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trouble {
    /// The first of the failures that came one after the other.
    pub since: i64,
    pub failures: u32,
    /// The feed was there and was not accepted, which no waiting changes.
    pub refused: bool,
    /// In words for somebody who knows nothing of Pacer.
    pub why: String,
}

fn file(data: &Path) -> PathBuf {
    data.join(FILE)
}

impl Trouble {
    pub fn read(data: &Path) -> Option<Self> {
        serde_json::from_slice(&fs::read(file(data)).ok()?).ok()
    }

    /// Whether it is worth a word.
    pub fn is_to_say(&self) -> bool {
        self.refused || self.failures >= FAILURES_TO_SAY
    }
}

/// What a look came to: a failure adds to the ones before, anything else ends them.
#[cfg_attr(not(feature = "self-update"), allow(dead_code))]
pub fn note(data: &Path, now: UtcMs, error: Option<&UpdateError>) {
    let path = file(data);
    let Some(error) = error else {
        let _ = fs::remove_file(path);
        return;
    };
    let before = Trouble::read(data);
    let trouble = Trouble {
        since: before.as_ref().map_or(now.0, |before| before.since),
        failures: before.map_or(0, |before| before.failures).saturating_add(1),
        refused: is_refusal(error),
        why: why(error),
    };
    if let Ok(text) = serde_json::to_vec(&trouble) {
        // For its owner alone, like what else is in the folder.
        let _ = pacer_platform_native::files::put(&path, &text, 0o600);
    }
}

#[cfg_attr(not(feature = "self-update"), allow(dead_code))]
fn is_refusal(error: &UpdateError) -> bool {
    !matches!(
        error,
        UpdateError::Network { .. } | UpdateError::Disk { .. } | UpdateError::Busy
    )
}

/// What a person can do something about, in plain words.
#[cfg_attr(not(feature = "self-update"), allow(dead_code))]
fn why(error: &UpdateError) -> String {
    match error {
        UpdateError::Network {
            why: NetworkError::Unreachable | NetworkError::TooSlow,
            ..
        } => "the update server cannot be reached".to_owned(),
        UpdateError::Network {
            why: NetworkError::Status(status),
            ..
        } => format!("the update server answered with an error (HTTP {status})"),
        UpdateError::Network { .. } => "the connection broke off or was not secure".to_owned(),
        UpdateError::FeedNotOurs | UpdateError::BuildNotOurs => {
            "what the server sent did not come from Pacer, so it was not installed".to_owned()
        }
        UpdateError::FeedExpired => {
            "the list of versions has expired, or the clock of this computer is wrong".to_owned()
        }
        UpdateError::FeedTooNew => {
            "this version is too old to read the list of versions".to_owned()
        }
        other => other.to_string(),
    }
}

/// How long ago, as a person says it. `None` is less than an hour.
pub fn since(now: UtcMs, then: i64) -> Option<String> {
    let hours = (now.0 - then) / (60 * 60 * 1000);
    match hours {
        ..1 => None,
        1 => Some("an hour".to_owned()),
        2..48 => Some(format!("{hours} hours")),
        _ => Some(format!("{} days", hours / 24)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder() -> PathBuf {
        let name = format!("pacer-trouble-{}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn offline() -> UpdateError {
        UpdateError::Network {
            what: "the update feed",
            why: NetworkError::Unreachable,
        }
    }

    #[test]
    fn a_night_offline_is_no_finding_but_two_failures_and_a_refusal_are() {
        let data = folder();
        note(&data, UtcMs(1_000), Some(&offline()));
        assert!(!Trouble::read(&data).unwrap().is_to_say());
        note(&data, UtcMs(9_000), Some(&offline()));
        let two = Trouble::read(&data).unwrap();
        assert!(two.is_to_say());
        assert_eq!((two.since, two.failures), (1_000, 2));
        note(&data, UtcMs(10_000), None);
        assert!(Trouble::read(&data).is_none());
        note(&data, UtcMs(10_000), Some(&UpdateError::FeedNotOurs));
        let refused = Trouble::read(&data).unwrap();
        assert!(refused.is_to_say() && refused.refused);
        assert!(refused.why.contains("did not come from Pacer"));
        let gone = UpdateError::Network {
            what: "the update feed",
            why: NetworkError::Status(503),
        };
        assert_eq!(
            why(&gone),
            "the update server answered with an error (HTTP 503)"
        );
        let _ = fs::remove_dir_all(&data);
    }
}
