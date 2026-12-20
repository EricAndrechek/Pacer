//! Claude Desktop, which runs Claude Code in two ways.
//!
//! The sessions of its Code tab have their transcripts among all the others. Its agents
//! have a folder for each session, laid out as Claude Code's own is, and no Claude Code
//! that a person starts looks there.
//!
//! It signs in by itself, so whoever is logged in to Claude Code has nothing to do with
//! either kind. What it keeps of a session is in a folder by the id of the account, and that
//! is where the account is known from. Nothing is read in there but the names of files, and
//! of the record of a session the one field that says which transcript is its: not its
//! title, and never a login.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fmt;
use std::fs::{self, DirEntry, File};
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use pacer_domain::AccountId;
use serde::Deserializer;
use serde::de::{IgnoredAny, MapAccess, Visitor};

use super::places::{Places, Root, is_there};
use crate::readings::REALM;

/// `<anything>/<account>/local_<id>.json`
const CODE: &str = "claude-code-sessions";
/// `<person>/<account>/local_<id>/.claude/projects`, and the same in `<account>/agent`,
/// each with its record beside it. By the person's id is the only way to tell them from
/// other things that are kept there.
const AGENTS: &str = "local-agent-mode-sessions";

const SESSION: &str = "local_";

/// What a line says it came by when Claude Desktop ran it: in its Code tab, or an agent.
pub const ENTRYPOINTS: [&str; 2] = ["claude-desktop", "local-agent"];

/// Every Claude Desktop on this computer, by the real path of what it keeps.
#[derive(Debug, Clone, Default)]
pub struct Desktop {
    installs: Vec<PathBuf>,
}

impl Desktop {
    /// Somebody can have several, for a login each. Then each has a folder by a name that
    /// begins the same, or anywhere, and somebody said where.
    pub fn find(places: &Places) -> Self {
        let all = places.apps.iter().flat_map(fs::read_dir);
        let all = all.flatten().flatten();
        let its = all.filter(|entry| entry.file_name().as_encoded_bytes().starts_with(b"Claude"));
        let its = its.map(|entry| entry.path());
        let its = its.chain(places.desktops.iter().cloned());
        let its = its.filter_map(|folder| fs::canonicalize(folder).ok());
        let mut installs: Vec<_> = its.filter(|folder| has_sessions(folder)).collect();
        installs.sort();
        installs.dedup();
        Self { installs }
    }

    /// The folders that all its agents' sessions come to be in.
    pub fn agents(&self) -> Vec<PathBuf> {
        let folders = self.installs.iter().map(|install| install.join(AGENTS));
        folders.filter(|folder| folder.is_dir()).collect()
    }

    /// The projects of each of its agents' sessions, and how many folders are there and
    /// could not be looked into.
    pub fn roots(&self) -> (Vec<Root>, u64) {
        let (mut roots, mut unread) = (vec![], 0);
        for (account, folder) in self.accounts(AGENTS, &mut unread) {
            for session in its_own(&folder, &mut unread) {
                let config = session.path().join(".claude");
                let projects = config.join("projects");
                // No link: one that leads to everybody's transcripts would make them its.
                if is_folder(&config) && is_folder(&projects) {
                    roots.push(Root {
                        account: Some(account.clone()),
                        ..Root::of_projects(projects)
                    });
                }
            }
        }
        (roots, unread)
    }

    /// The folders with sessions of one kind in them, and the account that each is of.
    fn accounts(&self, kind: &str, unread: &mut u64) -> Vec<(AccountId, PathBuf)> {
        let mut found = vec![];
        for install in &self.installs {
            for person in entries(&install.join(kind), unread) {
                if kind == AGENTS && !is_id(&person) {
                    continue;
                }
                for account in entries(&person.path(), unread) {
                    if !is_id(&account) {
                        continue;
                    }
                    let folder = account.path();
                    let name = account.file_name();
                    let account = AccountId::in_realm(REALM, &name.to_string_lossy());
                    if kind == AGENTS {
                        found.push((account.clone(), folder.join("agent")));
                    }
                    found.push((account, folder));
                }
            }
        }
        found
    }

    /// Whose each session is that has a record. `None` for one that two accounts have: it
    /// could be either.
    fn recorded(&self) -> HashMap<String, Option<AccountId>> {
        let mut found: HashMap<String, Option<AccountId>> = HashMap::new();
        let mut unread = 0; // one that cannot be read names nobody
        for kind in [CODE, AGENTS] {
            for (account, folder) in self.accounts(kind, &mut unread) {
                let records = its_own(&folder, &mut unread);
                let records = records.map(|record| record.path());
                let records =
                    records.filter(|path| path.extension().is_some_and(|it| it == "json"));
                for session in records.filter_map(|record| session_of(&record)) {
                    match found.entry(session) {
                        Entry::Vacant(place) => drop(place.insert(Some(account.clone()))),
                        Entry::Occupied(mut known) => {
                            if known.get().as_ref() != Some(&account) {
                                known.insert(None);
                            }
                        }
                    }
                }
            }
        }
        found
    }
}

/// Whether a Claude Desktop keeps its sessions in this folder.
pub fn has_sessions(folder: &Path) -> bool {
    let mut kinds = [CODE, AGENTS].iter();
    kinds.any(|kind| folder.join(kind).is_dir())
}

impl Places {
    /// How many sessions of Claude Desktop's agents there are, for who is asked what Pacer
    /// reads. `None` when Desktop has had no session of any kind here.
    pub fn sessions_of_desktop(&self) -> Option<usize> {
        let desktop = Desktop::find(self);
        (!desktop.installs.is_empty()).then(|| desktop.roots().0.len())
    }
}

/// What is in a folder, as far as it can be read. One that is not there has nothing in it.
fn entries(folder: &Path, unread: &mut u64) -> impl Iterator<Item = DirEntry> + use<> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => Some(entries),
        Err(error) => {
            *unread += u64::from(is_there(&error));
            None
        }
    };
    entries.into_iter().flatten().flatten()
}

/// The folders of its sessions and their records.
fn its_own(folder: &Path, unread: &mut u64) -> impl Iterator<Item = DirEntry> + use<> {
    let all = entries(folder, unread);
    all.filter(|entry| {
        entry
            .file_name()
            .as_encoded_bytes()
            .starts_with(SESSION.as_bytes())
    })
}

fn is_folder(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|found| found.is_dir())
}

/// Whether a name is an id such as Anthropic gives people and accounts: hexadecimal, in
/// groups of these lengths.
fn is_id(entry: &DirEntry) -> bool {
    let name = entry.file_name();
    let groups = name.to_str().unwrap_or_default().split('-');
    let groups = groups.map(|group| {
        let is_hex = group.bytes().all(|byte| byte.is_ascii_hexdigit());
        if is_hex { group.len() } else { 0 }
    });
    groups.eq([8, 4, 4, 4, 12])
}

/// Whose a session is, by what Claude Desktop wrote down. That is read when the first one
/// asks, and only then: most transcripts are no news, and then nobody does.
#[derive(Debug, Default)]
pub struct Records {
    desktop: Desktop,
    found: OnceLock<HashMap<String, Option<AccountId>>>,
}

impl Records {
    pub fn of(desktop: Desktop) -> Self {
        Self {
            desktop,
            found: OnceLock::new(),
        }
    }

    pub fn account(&self, session: &str) -> Option<&AccountId> {
        let found = self.found.get_or_init(|| self.desktop.recorded());
        found.get(session)?.as_ref()
    }
}

/// The session that a record is of, once it says so: at first it does not.
fn session_of(record: &Path) -> Option<String> {
    let mut session = None;
    let record = BufReader::new(File::open(record).ok()?);
    // That it did not end where it was left is an error, and none here.
    let _ = read_session(record, &mut session);
    session.filter(|session| !session.is_empty())
}

/// A record can be megabytes long, and there can be hundreds. This field is near the
/// beginning, so what comes after it is not read.
fn read_session(record: impl io::Read, into: &mut Option<String>) -> serde_json::Result<()> {
    struct Field<'a>(&'a mut Option<String>);

    impl<'de> Visitor<'de> for Field<'_> {
        type Value = ();

        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("the record of a session")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut record: A) -> Result<(), A::Error> {
            while let Some(name) = record.next_key::<String>()? {
                if name == "cliSessionId" {
                    *self.0 = record.next_value()?;
                    break;
                }
                record.next_value::<IgnoredAny>()?;
            }
            Ok(())
        }
    }

    serde_json::Deserializer::from_reader(record).deserialize_map(Field(into))
}

#[cfg(test)]
mod tests;
