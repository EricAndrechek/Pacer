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

/// Where a remote is, as `host/path`, or a folder on this machine. Empty when the
/// address names no repository that can be told with certainty.
///
/// The only way to make one is to parse a git address, and that drops the scheme,
/// user, password, port, query and fragment: an access token in a remote's address
/// can never reach a fact. When it cannot be told which part is which, nothing is
/// kept.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub struct RemoteAddress(String);

impl RemoteAddress {
    pub fn parse(address: &str) -> Self {
        let address = address.trim();
        let folder = address.strip_prefix("file://").unwrap_or(address);
        let begins = |with: &str| folder.starts_with(with);
        // `//` begins a host and not a folder.
        if (begins("/") && !begins("//")) || begins("./") || begins("../") || begins("~/") {
            return Self(folder.to_owned());
        }
        // First of all everything up to the last `@` goes, wherever it stands: a
        // password may hold an unescaped `@`, `/`, `#` or `?`, so nothing before it
        // can be taken for a host or a path.
        let (login, rest) = match address.rfind('@') {
            Some(at) => address.split_at(at + 1),
            None => ("", address),
        };
        // Unless it stands in a query, and what follows is the end of a token. With
        // a path and a query before it there is no telling.
        let login = after_scheme(login);
        if login.contains('/') && login.contains(['?', '#']) {
            return Self(String::new());
        }
        let has_scheme = address.contains("://") || address.starts_with("//");
        let rest = rest.split(['?', '#']).next().unwrap_or_default();
        let rest = after_scheme(rest);
        // In git's short form, `host:path`, the first colon starts the path; with
        // a scheme it starts a port.
        let end = rest
            .find(|c| c == '/' || (c == ':' && !has_scheme))
            .unwrap_or(rest.len());
        let (host, path) = rest.split_at(end);
        let host = host.split(':').next().unwrap_or_default();
        let path = path.trim_matches([':', '/']);
        // A space: not an address but a command to run (`ext::ssh -i key host`).
        if host.is_empty() || path.is_empty() || rest.contains(char::is_whitespace) {
            return Self(String::new());
        }
        Self(format!("{}/{path}", host.to_ascii_lowercase()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// After the last scheme, as some servers pass another's whole address on as a path.
fn after_scheme(address: &str) -> &str {
    let after = address.rsplit_once("://").map_or(address, |(_, rest)| rest);
    after.trim_start_matches('/')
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
    use proptest::prelude::*;
    use proptest::sample::select;

    use super::*;
    use crate::{Fact, Record, write_record};

    #[test]
    fn an_address_keeps_only_host_and_path() {
        for (address, expected) in [
            ("https://github.com/acme/app.git", "github.com/acme/app.git"),
            ("https://GitHub.com/acme/App", "github.com/acme/App"),
            (
                "https://secret@github.com:8443/acme/app?token=secret#secret",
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
            (
                "https://proxy.example/https://github.com/acme/app",
                "github.com/acme/app",
            ),
            ("/srv/git/app.git", "/srv/git/app.git"),
            ("/srv/app@2/app.git", "/srv/app@2/app.git"),
            ("../app", "../app"),
            ("file:///srv/git/app.git", "/srv/git/app.git"),
            // Names no repository, or not for certain.
            ("", ""),
            ("https://github.com", ""),
            ("https://github.com/acme/app?token=sec@ret", ""),
            ("https://github.com/acme/app?token=sec@ret/secret", ""),
            ("https://u:a?b@github.com/acme/app?token=sec@ret/secret", ""),
            ("ext::ssh -i secret git.example acme/app", ""),
        ] {
            let parsed = RemoteAddress::parse(address);
            assert_eq!(parsed.as_str(), expected, "{address}");
        }
    }

    proptest! {
        /// Whatever a password holds, and whatever comes before it.
        #[test]
        fn a_password_never_stays(
            scheme in select(vec![
                "https://", "ssh://", "http:///", "//", "", "file://", "https://proxy.example/https://",
            ]),
            password in "[Q@:/?#%. ]{0,9}",
        ) {
            let address = format!("{scheme}user:{password}@git.example/acme/app?x=1");
            let look = FolderObservation {
                provider: ProviderId::new("claude-code"),
                writer: WriterId::new("w1"),
                at: UtcMs(5),
                folder: "/w/acme".into(),
                state: FolderState::Repository,
                temporary: false,
                repository: Some(Repository {
                    remotes: vec![Remote {
                        name: "origin".into(),
                        address: RemoteAddress::parse(&address),
                        extras: Extras::default(),
                    }],
                    ..Repository::default()
                }),
                extras: Extras::default(),
            };
            let line = format!("{look:?}") + &write_record(&Record::Fact(Fact::from(look.clone())));
            prop_assert!(!line.contains('Q') && !line.contains("user"), "{}", line);
            let kept = look.repository.unwrap_or_default().remotes[0].address.to_string();
            // Nothing is the right answer only when the password looks like a path and a query.
            let unclear = password.contains('/') && password.contains(['?', '#']);
            prop_assert!(kept == "git.example/acme/app" || (unclear && kept.is_empty()), "{}", kept);
        }

        /// Reading a stored address parses it again, so that must change nothing.
        #[test]
        fn a_stored_address_stays_as_it_is(address in "[aB@:/?#.~ ]{0,12}|[a:/]{0,5}://[a:/.]{0,8}") {
            let parsed = RemoteAddress::parse(&address);
            prop_assert_eq!(RemoteAddress::parse(parsed.as_str()), parsed);
        }
    }
}
