//! What must outlive the daemon: when each token was last asked with. Otherwise one that
//! is started again and again would ask each time, and lock its person out of the answer.
//! None of it is secret. A token is named by a piece of its hash.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::{fs, io};

use pacer_domain::{AccountId, UtcMs};
use serde::{Deserialize, Serialize};

/// Tokens last for hours. After this long one is gone.
const FORGET_MS: i64 = 30 * 24 * 3_600_000;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Token {
    pub asked: Option<UtcMs>,
    /// How often it was refused since the last answer.
    pub times: u32,
    /// Not before this.
    pub cooling: Option<UtcMs>,
    /// The server does not know it any more, and will not again.
    pub is_over: bool,
    /// Who the server said it belongs to.
    pub account: Option<AccountId>,
}

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    pub tokens: BTreeMap<String, Token>,
    /// The last switch that was told of: as the log has it, and when it was.
    pub switched: Option<(String, UtcMs)>,
    #[serde(skip)]
    file: PathBuf,
}

impl Kept {
    /// One that cannot be read is begun anew.
    pub fn load(file: PathBuf) -> Self {
        let text = fs::read(&file).ok();
        let kept = text.and_then(|text| serde_json::from_slice(&text).ok());
        Self {
            file,
            ..kept.unwrap_or_default()
        }
    }

    pub fn save(&mut self, now: UtcMs) -> io::Result<()> {
        self.tokens.retain(|_, token| {
            let last = token.asked.map_or(now.0, |at| at.0);
            now.0 - last < FORGET_MS
        });
        let text = serde_json::to_vec(self)?;
        replace(&self.file, &text)
    }
}

/// Whoever reads the file, also after a power cut, finds all of the old or of the new one.
fn replace(file: &Path, text: &[u8]) -> io::Result<()> {
    let beside = file.with_extension("new");
    fs::write(&beside, text)?;
    fs::rename(&beside, file)
}
