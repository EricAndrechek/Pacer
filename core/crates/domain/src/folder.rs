//! What git said about a folder. It may be gone tomorrow, so it is written down
//! when first seen; which project that makes it is worked out later.

mod address;

use serde::{Deserialize, Serialize};

use crate::fact::{FactKey, Invalid, Kind, named};
use crate::open::open_enum;
use crate::{Extras, ProviderId, UtcMs, WriterId};

pub use address::RemoteAddress;

open_enum! {
    FolderState {
        Repository = "repository",
        /// It exists and is in no repository.
        Plain = "plain",
        /// Already gone when looked at. What it was is not known; `repository` is
        /// the checkout that still stood around it, if there was one.
        Gone = "gone",
    }
}

/// One look at one folder. Looked at again while it exists, because a remote can
/// change; every look is kept.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FolderObservation {
    pub provider: ProviderId,
    pub writer: WriterId,
    pub at: UtcMs,
    /// Exactly as requests name it.
    pub folder: String,
    pub state: FolderState,
    /// Inside a place the system clears by itself.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub temporary: bool,
    #[serde(rename = "repo", default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<Repository>,
    #[serde(flatten)]
    pub extras: Extras,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repository {
    /// The main checkout. Differs from `top` in a worktree.
    pub main: String,
    /// The top folder of the checkout the folder is in.
    pub top: String,
    /// The folder below `top`; empty at the top.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub subpath: String,
    /// When this repository was made on this machine, by `git init` or `git clone`. The
    /// same in all its worktrees and whatever its address becomes, and another one for
    /// another repository put in its place, or the same one cloned again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made: Option<UtcMs>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remotes: Vec<Remote>,
    /// Commits without a parent: evidence that two repositories are one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub first_commits: Vec<String>,
    /// The repository this one is a submodule of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(flatten)]
    pub extras: Extras,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Remote {
    pub name: String,
    pub address: RemoteAddress,
    #[serde(flatten)]
    pub extras: Extras,
}

impl Kind for FolderObservation {
    fn key(&self) -> FactKey {
        FactKey::join(&[
            "folder",
            self.writer.as_str(),
            &self.folder,
            &self.at.0.to_string(),
        ])
    }

    fn check(&self) -> Result<(), Invalid> {
        named("folder", &self.folder)
    }
}
