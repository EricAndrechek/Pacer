//! How far a transcript has been read, as the store keeps it.

use std::collections::BTreeSet;

use pacer_domain::UtcMs;
use pacer_ports::Pass;
use serde::{Deserialize, Serialize};

use super::READER;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    reader: u32,
    /// The end of the last complete line that was read.
    pub offset: u64,
    /// Of the bytes before it. Other bytes there mean that the file was rewritten
    /// or is another one, and that the place says nothing about it.
    pub tail: String,
    /// The file as it was found. While both are the same it is not opened.
    pub stamp: Stamp,
    /// What lines further on need from lines before.
    pub so_far: SoFar,
}

/// A file's size, and when it last changed, in nanoseconds since 1970.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    pub size: u64,
    pub modified: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SoFar {
    /// The latest time on any line that was looked at. `None` until the first
    /// line that says when, where and in which session it was written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<UtcMs>,
    /// The prompt being answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<String>,
    /// The session's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<Name>,
    /// When the last event about the name says it happened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub named_at: Option<UtcMs>,
    /// How many lines could not be read, and what else was used that is not counted. Of
    /// the whole file, so that it is said at every look and not only at the first.
    #[serde(default, skip_serializing_if = "is_none")]
    pub skipped: u64,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub uncounted: BTreeSet<String>,
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde gives a reference
fn is_none(count: &u64) -> bool {
    *count == 0
}

/// No more names than this: a few say that something is new, and a name with an id in it
/// would go on for ever.
const MOST_NAMES: usize = 16;

impl SoFar {
    /// What there is to say about a transcript that was read this far.
    pub fn pass(&self) -> Pass {
        Pass {
            skipped: self.skipped,
            uncounted: self.uncounted.clone(),
            ..Pass::default()
        }
    }

    pub fn add_uncounted(&mut self, names: BTreeSet<String>) {
        for name in names {
            if self.uncounted.len() < MOST_NAMES {
                self.uncounted.insert(name);
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Name {
    pub given_by: GivenBy,
    pub name: String,
}

/// Claude Code goes on writing the name it made up after a person has chosen
/// another, so the better one is kept and not the later. In that order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GivenBy {
    Model,
    Agent,
    Person,
}

impl Saved {
    pub fn new(offset: u64, tail: String, stamp: Stamp, so_far: SoFar) -> Self {
        Self {
            reader: READER,
            offset,
            tail,
            stamp,
            so_far,
        }
    }

    /// `None` for one that an older version wrote. What a newer one read needs no
    /// second look by this one: its facts are the better ones.
    pub fn read(state: &[u8]) -> Option<Self> {
        serde_json::from_slice(state)
            .ok()
            .filter(|saved: &Self| saved.reader >= READER)
    }

    pub fn write(&self) -> Vec<u8> {
        // Numbers and texts always become JSON.
        serde_json::to_vec(self).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_from_an_older_version_is_not_used() {
        let saved = Saved::new(7, "t".into(), Stamp::default(), SoFar::default());
        assert_eq!(Saved::read(&saved.write()), Some(saved.clone()));
        let of = |reader| Saved {
            reader,
            ..saved.clone()
        };
        assert_eq!(Saved::read(&of(READER - 1).write()), None);
        let newer = of(READER + 1);
        assert_eq!(Saved::read(&newer.write()), Some(newer));
        assert_eq!(Saved::read(b"{}"), None);
        assert_eq!(Saved::read(b""), None);
    }
}
