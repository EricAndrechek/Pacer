//! Whether an agent sees numbers (P1). Agents that did planned with them: they chose a
//! smaller model or did less, when all they were asked was to stop in time.

use std::path::{Path, PathBuf};

use pacer_platform_native::files::read_plain;

use super::file::session_tag;
use super::{Env, pace_folder};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pacing {
    /// Go, stop, and how to wait.
    Gate,
    Informed,
}

/// Who said so.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Said {
    Flag,
    Variable,
    /// `pacer mode`.
    Session,
    NobodyInSession,
    NobodyInTerminal,
}

impl Said {
    pub fn text(self) -> &'static str {
        match self {
            Self::Flag => "--pacing",
            Self::Variable => {
                "PACER_PACING (this session's environment, or a settings.json \"env\")"
            }
            Self::Session => "set for this session with `pacer mode`",
            Self::NobodyInSession => "the default inside a Claude Code session",
            Self::NobodyInTerminal => "the default outside a Claude Code session",
        }
    }
}

/// Where a session's own choice is, by its [`session_tag`].
pub fn mode_file(env: &Env, tag: &str) -> PathBuf {
    pace_folder(env).join(format!("mode-session-{tag}.json"))
}

impl Pacing {
    /// As `--pacing` has it, and the file of a session.
    pub fn word(self) -> &'static str {
        match self {
            Self::Gate => "gate",
            Self::Informed => "informed",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Gate => "gate-only",
            Self::Informed => "informed",
        }
    }

    pub fn named(word: &str) -> Option<Self> {
        match word.to_lowercase().as_str() {
            "gate" | "gate-only" | "gateonly" => Some(Self::Gate),
            "informed" => Some(Self::Informed),
            _ => None,
        }
    }

    /// The first of: `--pacing`, the user's `PACER_PACING`, what was set for the
    /// session, and what is usual there. One of them that makes no sense is passed over
    /// with a warning, except the first, which was typed just now.
    pub fn find(flag: Option<&str>, env: &Env) -> Result<(Self, Said, Vec<String>), String> {
        let unknown = |word: &str| format!("'{word}' is not a pacing mode (gate or informed)");
        if let Some(word) = flag {
            let mode = Self::named(word).ok_or_else(|| format!("--pacing {}", unknown(word)))?;
            return Ok((mode, Said::Flag, vec![]));
        }
        let mut warnings = vec![];
        if let Some(word) = env.get("PACER_PACING") {
            match Self::named(word) {
                Some(mode) => return Ok((mode, Said::Variable, warnings)),
                None => warnings.push(format!("PACER_PACING {}; ignoring it", unknown(word))),
            }
        }
        let session = env.get("CLAUDE_CODE_SESSION_ID");
        if let Some(tag) = session_tag(session) {
            let path = mode_file(env, &tag);
            match read(&path) {
                Some(Some(mode)) => return Ok((mode, Said::Session, warnings)),
                Some(None) => warnings.push(format!(
                    "the pacing mode file {} is unreadable; ignoring it (`pacer mode clear` removes it)",
                    path.display()
                )),
                None => {}
            }
        }
        let (usual, said) = match session {
            Some(_) => (Self::Gate, Said::NobodyInSession),
            None => (Self::Informed, Said::NobodyInTerminal),
        };
        Ok((usual, said, warnings))
    }
}

/// Nothing when there is no file, and nothing in it when it names no mode. Only a file, as
/// `pacer mode` writes it: not through a link, and not a pipe.
fn read(path: &Path) -> Option<Option<Pacing>> {
    let bytes = read_plain(path).ok()?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let mut lines = text.lines().filter(|line| line.contains("\"mode\""));
    Some(lines.find_map(|line| Pacing::named(line.split('"').nth(3)?)))
}
