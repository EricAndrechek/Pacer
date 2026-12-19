//! Whether an agent sees numbers (P1). Agents that did planned with them: they chose a
//! smaller model or did less, when all they were asked was to stop in time.

use std::fs;
use std::path::PathBuf;

use super::file::session_tag;
use super::{Env, pace_folder};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pacing {
    /// Go, stop, and how to wait.
    Gate,
    Informed,
}

impl Pacing {
    fn named(word: &str) -> Option<Self> {
        match word.to_lowercase().as_str() {
            "gate" | "gate-only" | "gateonly" => Some(Self::Gate),
            "informed" => Some(Self::Informed),
            _ => None,
        }
    }

    /// The first of: `--pacing`, the user's `PACER_PACING`, what was set for the
    /// session, and what is usual there. One of them that makes no sense is passed over
    /// with a warning, except the first, which was typed just now.
    pub fn resolve(flag: Option<&str>, env: &Env) -> Result<(Self, Vec<String>), String> {
        let unknown = |word: &str| format!("'{word}' is not a pacing mode (gate or informed)");
        if let Some(word) = flag {
            let mode = Self::named(word).ok_or_else(|| format!("--pacing {}", unknown(word)))?;
            return Ok((mode, vec![]));
        }
        let mut warnings = vec![];
        if let Some(word) = env.get("PACER_PACING") {
            match Self::named(word) {
                Some(mode) => return Ok((mode, warnings)),
                None => warnings.push(format!("PACER_PACING {}; ignoring it", unknown(word))),
            }
        }
        let session = env.get("CLAUDE_CODE_SESSION_ID");
        if let Some(tag) = session_tag(session) {
            let path = pace_folder(env).join(format!("mode-session-{tag}.json"));
            match read(&path) {
                Some(Some(mode)) => return Ok((mode, warnings)),
                Some(None) => warnings.push(format!(
                    "the pacing mode file {} is unreadable; ignoring it (`pacer mode clear` removes it)",
                    path.display()
                )),
                None => {}
            }
        }
        let usual = if session.is_some() {
            Self::Gate
        } else {
            Self::Informed
        };
        Ok((usual, warnings))
    }
}

/// Nothing when there is no file, and nothing in it when it names no mode.
fn read(path: &PathBuf) -> Option<Option<Pacing>> {
    let bytes = fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let mut lines = text.lines().filter(|line| line.contains("\"mode\""));
    Some(lines.find_map(|line| Pacing::named(line.split('"').nth(3)?)))
}
