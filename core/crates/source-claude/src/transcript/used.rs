//! Which Claude Code was used last. Its version decides whether it can have plugins, and
//! what is installed need not be what runs: an editor brings its own.

use std::fmt;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::str::FromStr;

use pacer_domain::UtcMs;
use serde::Deserialize;

use super::files::{Transcript, find};
use super::{Places, time};

/// Enough for the last answer, unless something very long came after it.
const END: u64 = 512 * 1024;
/// Files to look into for one. A session can have been opened and left.
const FILES: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ClientVersion([u32; 3]);

impl ClientVersion {
    /// The first that reads the plugins' kind of hook. 2.1.280 prints a line about it at
    /// every start instead.
    pub const FIRST_WITH_PLUGINS: Self = Self([2, 1, 321]);

    pub fn has_plugins(self) -> bool {
        self >= Self::FIRST_WITH_PLUGINS
    }
}

impl FromStr for ClientVersion {
    type Err = ();

    /// What comes after the third number is no part of it: `2.1.353 (Claude Code)`.
    fn from_str(text: &str) -> Result<Self, ()> {
        let mut numbers = text.trim().splitn(3, '.').map(|part| {
            let end = part.find(|c: char| !c.is_ascii_digit());
            part[..end.unwrap_or(part.len())].parse::<u32>()
        });
        let mut next = || numbers.next().and_then(Result::ok).ok_or(());
        Ok(Self([next()?, next()?, next()?]))
    }
}

impl fmt::Display for ClientVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [major, minor, patch] = self.0;
        write!(f, "{major}.{minor}.{patch}")
    }
}

/// The last answer in the transcripts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Used {
    pub client: ClientVersion,
    pub at: UtcMs,
}

impl Places {
    pub fn last_used(&self) -> Option<Used> {
        let transcripts = find(&self.projects(), None);
        let newest = transcripts.iter().take(FILES);
        let found = newest.filter_map(|Transcript { path, .. }| last_answer(path));
        found.max_by_key(|used| used.at)
    }
}

#[derive(Deserialize)]
struct Line<'a> {
    r#type: &'a str,
    version: &'a str,
    timestamp: &'a str,
    #[serde(rename = "requestId")]
    _request: &'a str,
}

fn last_answer(path: &Path) -> Option<Used> {
    let end = end_of(path).ok()?;
    let end = String::from_utf8_lossy(&end);
    end.lines().rev().find_map(|line| {
        let line: Line = serde_json::from_str(line).ok()?;
        let is_answer = line.r#type == "assistant";
        let client = line.version.parse().ok().filter(|_| is_answer)?;
        let at = time::parse(line.timestamp)?;
        Some(Used { client, at })
    })
}

fn end_of(path: &Path) -> io::Result<Vec<u8>> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    file.seek(SeekFrom::Start(size.saturating_sub(END)))?;
    let mut end = vec![];
    file.take(END).read_to_end(&mut end)?;
    Ok(end)
}

#[cfg(test)]
mod tests {
    use super::super::testing::Folder;
    use super::*;

    #[test]
    fn versions_are_compared_by_number() {
        let version = |text: &str| text.parse::<ClientVersion>().expect(text);
        assert!(version("2.1.1000") > version("2.1.353"));
        assert_eq!(version("2.1.353 (Claude Code)\n"), version("2.1.353"));
        assert!(version("2.1.321").has_plugins() && !version("2.1.320").has_plugins());
        assert!(version("3.0.0").has_plugins());
        for text in ["", "2.1", "x.1.2", "2..1"] {
            assert!(text.parse::<ClientVersion>().is_err(), "{text}");
        }
    }

    #[test]
    fn the_last_answer_says_which_one_is_in_use() {
        let home = Folder::new();
        let places = Places {
            home: home.path().to_owned(),
            ..Places::default()
        };
        assert_eq!(places.last_used(), None);
        let line = |kind: &str, version: &str, minute: u32| {
            format!(
                r#"{{"type":"{kind}","version":"{version}","requestId":"r","timestamp":"2026-12-01T10:{minute:02}:00.000Z"}}"#
            )
        };
        let old = [line("assistant", "2.1.280", 5), line("user", "2.1.999", 9)];
        home.file(".claude/projects/acme/s1.jsonl", &old.join("\n"));
        let new = [line("assistant", "2.1.353", 7), "{\"type\":\"assis".into()];
        home.file(".claude/projects/acme/s2.jsonl", &new.join("\n"));
        let used = places.last_used().expect("an answer");
        assert_eq!(used.client.to_string(), "2.1.353");
        assert_eq!(used.at, UtcMs(1_796_119_620_000));
    }
}
