//! What was written and is in no total: lines that could not be read, or not in full.
//!
//! The store keeps it beside the facts, so that an answer says what it is missing whoever
//! read those lines, and as long as that matters. Like a [`crate::Checkpoint`] it belongs to
//! this machine and is not exported. Nothing in it is from inside a line but when it was
//! written, the version of the agent, and the name of a number.

use pacer_domain::{ProviderId, Slot, SourceId};

/// Why a line is in no total.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Why {
    /// It is broken: cut off by a crash or a full disk, or two in one. That happens, it
    /// never heals, and it says nothing about any other line.
    Broken,
    /// It is the last one and has no end. While that is new, it is still being written.
    Unfinished,
    /// It is sound, and as far as one can tell about something that was used, but says so in
    /// a way that this version does not know.
    Unknown,
    /// Its request is counted, but for the number by this name.
    Uncounted(String),
}

impl Why {
    /// As a word, and the name of the number: how a store keeps it.
    pub fn parts(&self) -> (&'static str, &str) {
        match self {
            Self::Broken => ("broken", ""),
            Self::Unfinished => ("unfinished", ""),
            Self::Unknown => ("unknown", ""),
            Self::Uncounted(name) => ("uncounted", name),
        }
    }

    /// The opposite of [`Why::parts`].
    pub fn of(word: &str, name: &str) -> Option<Self> {
        match word {
            "broken" => Some(Self::Broken),
            "unfinished" => Some(Self::Unfinished),
            "unknown" => Some(Self::Unknown),
            "uncounted" => Some(Self::Uncounted(name.to_owned())),
            _ => None,
        }
    }

    /// Whether the agent says something that this version does not know, where the others
    /// are accidents.
    pub fn is_new(&self) -> bool {
        matches!(self, Self::Unknown | Self::Uncounted(_))
    }
}

/// Lines of one kind that were written in one quarter of an hour.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Gap {
    /// When they say they were written. Else when what is before them was, or their file.
    pub at: Slot,
    pub why: Why,
    /// The version of the agent that wrote them, if they say.
    pub client: Option<String>,
    pub lines: u64,
}

/// All that one thing, such as a file, has in it and is in no total. It takes the place of
/// what was said of that thing before, so to say it twice changes nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gaps {
    pub provider: ProviderId,
    pub source: SourceId,
    /// The same as its [`crate::Checkpoint::item`], for a thing that is read again. Else any
    /// name that no other of its source has.
    pub item: String,
    /// It is no longer there, as a file that was deleted or a message that was read, so no
    /// later version can make good what is missing.
    pub gone: bool,
    /// One for each time, reason and version.
    pub gaps: Vec<Gap>,
}

/// A [`Gap`] of all things together.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Missed {
    pub provider: ProviderId,
    pub gap: Gap,
    /// What they were in is no longer there.
    pub gone: bool,
}
