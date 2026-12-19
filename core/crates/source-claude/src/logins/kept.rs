//! What must outlive the daemon: when each token was last asked with. Otherwise one that
//! is started again and again would ask each time, and lock its person out of the answer.
//! None of it is secret. A token is named by a piece of its hash.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::{fs, io};

use pacer_domain::{AccountId, UtcMs};
use serde::{Deserialize, Serialize};

use super::schedule;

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

    /// Brings back what lies ahead of `now`: it was written by a clock that was wrong. Says
    /// whether there was anything, which is then to be saved.
    pub fn set_right(&mut self, now: UtcMs) -> bool {
        let mut is_new = false;
        for token in self.tokens.values_mut() {
            let was = (token.asked, token.cooling);
            let is = schedule::set_right(token.asked, token.cooling, token.times, now);
            (token.asked, token.cooling) = is;
            is_new |= was != is;
        }
        if let Some((_, at)) = self.switched.as_mut().filter(|(_, at)| *at > now) {
            *at = now;
            is_new = true;
        }
        is_new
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

/// Whoever reads the file, also after a power cut, finds all of the old or of the new one:
/// it is on the disk before it takes the place of the old. For its owner alone, as the other
/// files of Pacer's are.
fn replace(file: &Path, text: &[u8]) -> io::Result<()> {
    use std::io::Write as _;

    let beside = file.with_extension("new");
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut new = options.open(&beside)?;
    new.write_all(text)?;
    new.sync_all()?;
    drop(new);
    fs::rename(&beside, file)
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn what_is_kept_is_for_its_owner_alone_and_leaves_nothing_beside_it() {
        let folder = std::env::temp_dir().join(format!("pacer-kept-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let file = folder.join("limits-asked.json");
        let mut kept = Kept::load(file.clone());
        kept.save(UtcMs(1_000)).unwrap();
        kept.save(UtcMs(2_000)).unwrap();
        let mode = fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let names: Vec<_> = fs::read_dir(&folder).unwrap().flatten().collect();
        assert_eq!(names.len(), 1);
        let _ = fs::remove_dir_all(&folder);
    }
}
