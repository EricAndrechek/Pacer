//! What the feed says: which versions there are, and for whom. The format and the
//! reasons are in `core/docs/update-feed.md`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use pacer_domain::UtcMs;
use serde::{Deserialize, Serialize};

use crate::{UpdateError, Version};

pub const FORMAT: u32 = 1;
const HOUR_MS: i64 = 60 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Feed {
    pub format: u32,
    /// A signed feed of one channel cannot be shown to a machine on another.
    pub channel: String,
    /// When it was signed. Each feed is newer than the one before, so a machine that
    /// has seen a newer one refuses this one.
    pub issued: UtcMs,
    /// From then on it is refused by everyone, so an old one can be shown to a new
    /// machine only for so long.
    pub expires: UtcMs,
    /// Newest first.
    pub releases: Vec<Release>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Release {
    pub version: Version,
    pub published: UtcMs,
    /// Machines take it one after the other over this many hours. 0: all at once.
    #[serde(default)]
    pub rollout_hours: u32,
    /// The oldest version that can go straight to this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimum: Option<Version>,
    /// Taken back: nobody is given it any more. Machines that have it stay on it
    /// until there is a newer one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pulled: bool,
    /// By [`target`].
    pub builds: BTreeMap<String, Build>,
}

/// One program file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Build {
    pub url: String,
    pub size: u64,
    pub sha256: Sha256,
}

/// Which of a release's builds this program is, like `linux-x86_64`.
pub fn target() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

impl Feed {
    /// `text` must have come out of [`crate::open`].
    pub fn read(text: &[u8]) -> Result<Self, UpdateError> {
        #[derive(Deserialize)]
        struct Format {
            format: u32,
        }
        let broken = |_| UpdateError::FeedUnreadable;
        let Format { format } = serde_json::from_slice(text).map_err(broken)?;
        if format != FORMAT {
            return Err(UpdateError::FeedTooNew);
        }
        serde_json::from_slice(text).map_err(broken)
    }

    /// The text to sign. The install script reads it too, with no more than `sed`
    /// and `awk`, so the fields stay in this order.
    pub fn write(&self) -> Result<String, UpdateError> {
        let text = serde_json::to_string_pretty(self).map_err(|_| UpdateError::FeedUnreadable)?;
        Ok(text + "\n")
    }

    /// What is wrong with it, for whoever is about to sign it. A machine does not
    /// ask: it trusts what is signed, and a mistake found there helps nobody.
    pub fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if !is_word(&self.channel) {
            problems.push("the channel must be a word of small letters".into());
        }
        if self.expires <= self.issued {
            problems.push("it expires before it is issued".into());
        }
        if !self.releases.is_sorted_by(|a, b| a.version > b.version) {
            problems.push("the releases must be newest first, each version once".into());
        }
        let mut urls = BTreeSet::new();
        for release in &self.releases {
            let mut add = |what: &str| problems.push(format!("{}: {what}", release.version));
            if release.minimum.is_some_and(|min| min > release.version) {
                add("its minimum is newer than itself");
            }
            if release.published > self.issued {
                add("it is published after the feed is issued");
            }
            if release.builds.is_empty() {
                add("it has no builds");
            }
            for (target, build) in &release.builds {
                if !build.url.starts_with("https://") || !build.url.bytes().all(is_plain) {
                    add(&format!("{target}: its address must be a plain https one"));
                }
                if build.size == 0 {
                    add(&format!("{target}: it is empty"));
                }
                if !urls.insert(&build.url) {
                    add(&format!("{target}: two builds have this address"));
                }
            }
        }
        problems
    }
}

fn is_word(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_lowercase())
}

/// Nothing that JSON writes differently or a shell could stumble over.
fn is_plain(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b":/.-_+%".contains(&byte)
}

impl Release {
    /// When this machine's turn comes. The place in the queue is a fixed one for each
    /// machine and version, so asking again does not change it, and it is not the same
    /// machines that go first every time. The machine's id stays here.
    pub fn turn(&self, machine: &str) -> UtcMs {
        let place = Sha256::of(format!("{machine} {}", self.version).as_bytes()).0;
        // A share of the hours, from 0 up to but not including 1, in 65536ths.
        let share = i64::from(u16::from_be_bytes([place[0], place[1]]));
        let wait = i64::from(self.rollout_hours) * HOUR_MS / 65_536 * share;
        UtcMs(self.published.0.saturating_add(wait))
    }
}

/// Written as `sha256sum` writes it.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Sha256(pub [u8; 32]);

impl Sha256 {
    pub fn of(bytes: &[u8]) -> Self {
        use sha2::Digest as _;
        Self(sha2::Sha256::digest(bytes).into())
    }
}

impl TryFrom<String> for Sha256 {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        let digit = |byte: u8| (byte as char).to_digit(16).map(|digit| digit as u8);
        if text.len() != 64 {
            return Err("a SHA-256 is 64 digits");
        }
        let mut bytes = [0; 32];
        let (pairs, _) = text.as_bytes().as_chunks();
        for (byte, [high, low]) in bytes.iter_mut().zip(pairs) {
            let (high, low) = digit(*high)
                .zip(digit(*low))
                .ok_or("a SHA-256 is hexadecimal")?;
            *byte = high << 4 | low;
        }
        Ok(Self(bytes))
    }
}

impl From<Sha256> for String {
    fn from(hash: Sha256) -> Self {
        hash.to_string()
    }
}

impl fmt::Display for Sha256 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for Sha256 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

#[cfg(test)]
mod tests;
