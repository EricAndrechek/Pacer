//! What git said about a folder. It may be gone tomorrow, so it is written down
//! when first seen; which project that makes it is worked out later.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::fact::{FactKey, Invalid, Kind, named};
use crate::open::open_enum;
use crate::{Extras, ProviderId, UtcMs, WriterId};

open_enum! {
    FolderState {
        Repository = "repository",
        /// It exists and is in no repository.
        Plain = "plain",
        /// Already gone when first looked at, so nothing is known about it.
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

/// Where a remote is, as `host/path`. The only way to make one is to parse a git
/// address, and that drops the scheme, user, password, port, query and fragment:
/// an access token in a remote's address can never reach a fact.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub struct RemoteAddress(String);

impl RemoteAddress {
    pub fn parse(address: &str) -> Self {
        let address = address.trim().split(['?', '#']).next().unwrap_or_default();
        let (has_scheme, rest) = match address.split_once("://") {
            Some((_, rest)) => (true, rest),
            None => (false, address),
        };
        if rest.starts_with(['/', '.', '~']) {
            return Self(rest.to_owned()); // a folder on this machine
        }
        // Everything up to the last `@` goes, wherever it stands. A password may
        // hold an unescaped `@`, `:` or `/`, and a path cut short by mistake does
        // less harm than a secret kept by mistake.
        let rest = rest.rsplit('@').next().unwrap_or_default();
        // In git's short form, `host:path`, the first colon starts the path; with
        // a scheme it starts a port.
        let end = rest
            .find(|c| c == '/' || (c == ':' && !has_scheme))
            .unwrap_or(rest.len());
        let (host, path) = rest.split_at(end);
        let host = host
            .split(':')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        Self(format!("{host}/{}", path.trim_matches([':', '/'])))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<String> for RemoteAddress {
    fn from(address: String) -> Self {
        Self::parse(&address)
    }
}

impl From<RemoteAddress> for String {
    fn from(address: RemoteAddress) -> Self {
        address.0
    }
}

impl fmt::Display for RemoteAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_keeps_only_host_and_path() {
        for (address, expected) in [
            ("https://github.com/acme/app.git", "github.com/acme/app.git"),
            ("https://GitHub.com/acme/App", "github.com/acme/App"),
            (
                "https://user:secret@github.com/acme/app",
                "github.com/acme/app",
            ),
            (
                "https://secret@github.com:8443/acme/app?token=secret#secret",
                "github.com/acme/app",
            ),
            (
                "https://user:sec/ret@x@github.com/acme/app",
                "github.com/acme/app",
            ),
            (
                "ssh://git@git.globex.example:2222/acme/app",
                "git.globex.example/acme/app",
            ),
            ("git@github.com:acme/app.git", "github.com/acme/app.git"),
            ("user:secret@github.com/acme/app", "github.com/acme/app"),
            ("work-alias:acme/app", "work-alias/acme/app"),
            ("git@github.com:/srv/app", "github.com/srv/app"),
            ("/srv/git/app.git", "/srv/git/app.git"),
            ("../app", "../app"),
            ("file:///srv/git/app.git", "/srv/git/app.git"),
        ] {
            let parsed = RemoteAddress::parse(address);
            assert_eq!(parsed.as_str(), expected, "{address}");
            assert!(!parsed.as_str().contains("secret"), "{address}");
            // Reading a stored address parses it again, so that must change nothing.
            assert_eq!(RemoteAddress::parse(parsed.as_str()), parsed, "{address}");
        }
    }
}
