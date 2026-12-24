//! What must outlive the daemon: when each token was last asked with. Otherwise one that
//! is started again and again would ask each time, and lock its person out of the answer.
//! None of it is secret. A token is named by a piece of its hash.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::{fs, io};

use pacer_domain::{AccountId, UtcMs};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};

use super::keychain::InKeychain;
use super::seen::{Seen, is_later};
use super::{file, schedule};

/// Tokens last for hours. After this long one is gone.
const FORGET_MS: i64 = 30 * 24 * 3_600_000;

/// What came of a question. A word of these and no other, as the file is read by whoever
/// looks for trouble and pasted into issues: never what a server said, and never an
/// address, which can be a proxy's with a password in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Answered,
    /// Nobody was reached, or not safely.
    NoNetwork,
    /// The server does not say it, as where an organization does not allow it.
    Refused,
    TooOften,
    /// The login is not accepted any more.
    SignedOut,
    /// The answer has a form that this version does not know.
    NotUnderstood,
}

/// The last question with a token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Last {
    pub outcome: Outcome,
    pub at: UtcMs,
}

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
    /// Somebody took it away (`pacer tokens remove`): it is not kept again, and nobody asks
    /// with it, until somebody adds it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub is_left: bool,
    /// Until when that stands: as long as the token could still be good, so that it does not
    /// come back from where it was found, as from Claude Desktop's logins read again. For good
    /// where this is not there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left_until: Option<UtcMs>,
    /// Who the server said it belongs to.
    pub account: Option<AccountId>,
    #[serde(deserialize_with = "if_known", skip_serializing_if = "Option::is_none")]
    pub last: Option<Last>,
}

/// The end of an account's freshest login of those that end (`refreshTokenExpiresAt`), as it
/// was seen last: so that it is known also once no token of that login is read any more, as of
/// an account that claude-swap keeps in a Mac's keychain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ending {
    pub ends: UtcMs,
    /// claude-swap's number for the account, where the login was one of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swap: Option<u64>,
}

/// Claude Desktop's key was asked for at `at`, when its logins were these.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopRead {
    pub fingerprint: String,
    pub at: UtcMs,
}

/// Nothing for what a later version wrote: the rest of the file counts all the same.
fn if_known<'de, D, T>(from: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned + Default,
{
    let value = serde_json::Value::deserialize(from)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

/// The ordinary login in [`Kept::own`].
pub const ORDINARY: &str = "";

/// That of another folder, which does not say where somebody has it.
pub fn own_name(folder: &Path) -> String {
    file::hash_of(&folder.display().to_string())
}

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    pub tokens: BTreeMap<String, Token>,
    /// The last switch that was told of: as the log has it, and when it was.
    pub switched: Option<(String, UtcMs)>,
    /// Claude Code's own logins at the last look. The ordinary one has no name here, and
    /// another one does not say where somebody has it: this file is pasted into issues.
    #[serde(
        deserialize_with = "if_known",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub own: BTreeMap<String, Seen>,
    /// The keychain at the last look into it, where there is one that may be read.
    #[serde(deserialize_with = "if_known", skip_serializing_if = "Option::is_none")]
    pub keychain: Option<InKeychain>,
    /// The latest that it ever was, as far as the clock can be believed.
    pub latest: Option<UtcMs>,
    /// When Claude Desktop's key was read for each of its installs, and what the encrypted
    /// logins were then. No secret: a hash of what nobody can read without the key.
    #[serde(
        deserialize_with = "if_known",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub desktop: BTreeMap<String, DesktopRead>,
    /// When the keychain said no to it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub desktop_no: Option<UtcMs>,
    /// Of each account whose login ends, its freshest. None of it is secret.
    #[serde(
        deserialize_with = "if_known",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub logins: BTreeMap<AccountId, Ending>,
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

    /// The login in one of Claude Code's folders at the last look, the ordinary one or not.
    pub fn seen_in(&self, folder: &Path) -> Option<&Seen> {
        let named = self.own.get(&own_name(folder));
        named.or_else(|| self.own.get(ORDINARY))
    }

    /// See [`super::seen::Now::is_doubtful`].
    pub fn is_doubtful(&self, now: UtcMs) -> bool {
        self.latest.is_some_and(|latest| is_later(latest, now))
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
            if let Some(last) = token.last.as_mut().filter(|last| last.at > now) {
                last.at = now;
                is_new = true;
            }
        }
        if let Some((_, at)) = self.switched.as_mut().filter(|(_, at)| *at > now) {
            *at = now;
            is_new = true;
        }
        is_new
    }

    pub fn save(&mut self, now: UtcMs) -> io::Result<()> {
        // A token that somebody took away is kept, however long ago it was asked with, while
        // its removal stands: a few bytes for each.
        self.tokens.retain(|_, token| {
            let last = token.asked.map_or(now.0, |at| at.0);
            let is_left = token.is_left && token.left_until.is_none_or(|until| until > now);
            is_left || now.0 - last < FORGET_MS
        });
        self.logins
            .retain(|_, ending| super::asking::is_remembered(ending, now));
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
    // The days that tests go through have thousands of these.
    if !cfg!(test) {
        new.sync_all()?;
    }
    drop(new);
    fs::rename(&beside, file)
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn a_word_of_a_later_version_takes_nothing_else_away() {
        let folder = std::env::temp_dir().join(format!("pacer-word-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let file = folder.join("limits-asked.json");
        let text = r#"{"tokens":{"a":{"asked":5,"last":{"outcome":"on_strike","at":5}},
            "b":{"asked":6,"last":{"outcome":"too_often","at":6}},"c":{"asked":7}}}"#;
        fs::write(&file, text).unwrap();
        let kept = Kept::load(file);
        let last = |id: &str| (kept.tokens[id].asked, kept.tokens[id].last);
        let too_often = Last {
            outcome: Outcome::TooOften,
            at: UtcMs(6),
        };
        assert_eq!(last("a"), (Some(UtcMs(5)), None));
        assert_eq!(last("b"), (Some(UtcMs(6)), Some(too_often)));
        assert_eq!(last("c"), (Some(UtcMs(7)), None));
        let _ = fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_removal_outlives_the_month_that_a_token_is_remembered_while_the_token_may_be_good() {
        let folder = std::env::temp_dir().join(format!("pacer-left-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let mut kept = Kept::load(folder.join("limits-asked.json"));
        let day = 24 * 3_600_000;
        let left = |until: Option<i64>| Token {
            asked: Some(UtcMs(0)),
            is_left: true,
            left_until: until.map(UtcMs),
            ..Token::default()
        };
        kept.tokens.insert("for-good".into(), left(None));
        kept.tokens
            .insert("still-good".into(), left(Some(400 * day)));
        kept.tokens.insert("ended".into(), left(Some(40 * day)));
        kept.tokens.insert(
            "asked".into(),
            Token {
                asked: Some(UtcMs(0)),
                ..Token::default()
            },
        );
        kept.save(UtcMs(100 * day)).unwrap();
        let kept = Kept::load(folder.join("limits-asked.json"));
        let ids: Vec<_> = kept.tokens.keys().map(String::as_str).collect();
        assert_eq!(ids, ["for-good", "still-good"]);
        let _ = fs::remove_dir_all(&folder);
    }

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
