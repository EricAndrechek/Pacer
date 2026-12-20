//! `/v1/store`: how large what Pacer keeps is, and how far it is with what it reads in.

use serde::Serialize;

use crate::Moment;

/// Where the answer is.
pub const STORE: &str = "/v1/store";

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreNow {
    pub schema_version: u32,
    pub generated_at: Moment,
    /// On the disk.
    pub bytes: u64,
    /// What agents keep themselves, which Pacer reads and never changes. Once all of it is read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transcripts: Option<Transcripts>,
    /// Everything that was there when the daemon began has been looked at.
    pub is_read: bool,
    /// Until then, once it is known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reading: Option<Reading>,
    /// The last `pacer import`, or the one that runs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub import: Option<Import>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Transcripts {
    pub files: u64,
    pub bytes: u64,
}

/// Files with something new in them, and how many of them are read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Reading {
    pub files: usize,
    pub of: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Import {
    /// Of the program that did it.
    pub version: String,
    pub began_at: Moment,
    /// What it is at, for a person, while it runs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doing: Option<String>,
    /// Also absent where it was cut off.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<Moment>,
    /// All of it arrived, and was compared.
    pub is_whole: bool,
    /// Why not, in a sentence.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trouble: Option<String>,
}
