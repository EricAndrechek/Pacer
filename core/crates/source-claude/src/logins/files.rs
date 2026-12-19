//! Every login there is in a file: Claude Code's own, and the ones a switcher keeps.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, Permissions};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use pacer_domain::{AccountId, UtcMs, Zone};

use super::file::{self, Login, NoLogin};
use super::kept::Kept;
use super::schedule::Lane;
use super::switcher;
use crate::Places;

/// Where a login was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Name {
    /// The one Claude Code uses when nobody says otherwise.
    Ordinary,
    Folder(PathBuf),
    /// Of claude-swap, by its number.
    Parked(u64),
}

/// One token, wherever it was found.
pub struct Found<'a> {
    pub id: &'a str,
    pub login: &'a Login,
    pub names: Vec<Name>,
    pub account: Option<AccountId>,
    pub lane: Lane,
}

type Mark = Option<(Option<SystemTime>, u64, Permissions)>;

pub struct Files {
    pub places: Places,
    /// Where an account switcher may have its own.
    folders: [PathBuf; 2],
    /// By folder, the ordinary one first.
    pub own: Vec<(PathBuf, Result<Login, NoLogin>)>,
    pub switcher: switcher::Seen,
    /// Of everything that was looked at, to look again when something changes.
    marks: BTreeMap<PathBuf, Mark>,
    /// One was half written, perhaps, and may look no different when it is done. It is
    /// read once more.
    pub is_unsure: bool,
    /// Since when the ordinary login has been one whose account nobody told yet.
    pub unnamed_since: Option<UtcMs>,
}

impl Files {
    pub fn new(places: Places, xdg_data_home: Option<&OsString>) -> Self {
        Self {
            folders: switcher::folders(&places.home, xdg_data_home),
            places,
            own: vec![],
            switcher: switcher::Seen::default(),
            marks: BTreeMap::new(),
            is_unsure: false,
            unnamed_since: None,
        }
    }

    /// Reads all of them again if one changed. Says whether.
    pub fn look(&mut self, zone: &Zone) -> bool {
        let folders = self.places.folders();
        let own = folders.iter().flat_map(|folder| {
            let files = [file::FILE, file::SEALED];
            files.map(|name| folder.join(name))
        });
        let theirs = self.folders.iter().flat_map(|it| switcher::files(it));
        let marks = own.chain(theirs).map(|file| {
            let mark = mark(&file);
            (file, mark)
        });
        let marks: BTreeMap<_, _> = marks.collect();
        let changed = marks != self.marks;
        if !changed && !self.is_unsure {
            return false;
        }
        self.marks = marks;
        self.read(zone);
        let mut own = self.own.iter();
        let half = own.any(|(_, login)| matches!(login, Err(NoLogin::Unreadable)));
        self.is_unsure = changed && half;
        true
    }

    pub fn read(&mut self, zone: &Zone) {
        let before = self.ordinary().map(|login| login.id.clone());
        let folders = self.places.folders().into_iter();
        self.own = folders
            .map(|folder| {
                let login = file::of_folder(&folder);
                (folder, login)
            })
            .collect();
        // Claude Code uses `~/.claude`, which is the last of two, or the first that it was
        // told of. Another counts where that one has no file for it.
        let given = self.places.config_dir.as_ref();
        if given.is_none_or(|given| given.is_empty()) {
            self.own.reverse();
        }
        self.own
            .sort_by_key(|(_, login)| matches!(login, Err(NoLogin::Missing)));
        let mut theirs = self.folders.iter();
        let theirs = theirs.find_map(|folder| switcher::read(folder, zone));
        self.switcher = theirs.unwrap_or_default();

        let login = self.ordinary();
        let new = login.filter(|login| before.as_ref() != Some(&login.id));
        if let Some(since) = new.map(|login| login.since) {
            self.unnamed_since.get_or_insert(since);
        }
    }

    /// A switcher's clock was as wrong as ours, and it may never write again.
    pub fn set_right(&mut self, now: UtcMs) {
        let accounts = self.switcher.accounts.iter_mut();
        for shared in accounts.filter_map(|it| it.shared.as_mut()) {
            shared.other = shared.other.set_right(now);
        }
    }

    fn ordinary(&self) -> Option<&Login> {
        let (_, login) = self.own.first()?;
        login.as_ref().ok()
    }

    pub fn of_number(&self, number: u64) -> Option<&switcher::Account> {
        let mut accounts = self.switcher.accounts.iter();
        accounts.find(|account| account.number == number)
    }

    /// Every token there is, each once.
    pub fn found(&self, kept: &Kept) -> Vec<Found<'_>> {
        let own = self.own.iter().enumerate();
        let own = own.map(|(nth, (folder, login))| match nth {
            // The switcher asks with the login in use, wherever its own copy is.
            0 => (Name::Ordinary, login, self.switcher.active),
            _ => (Name::Folder(folder.clone()), login, None),
        });
        let parked = self.switcher.accounts.iter();
        let parked = parked.map(|it| (Name::Parked(it.number), &it.login, Some(it.number)));

        let mut found: Vec<Found> = vec![];
        for (name, login, number) in own.chain(parked) {
            let Ok(login) = login else {
                continue;
            };
            let by_number = number.and_then(|number| self.of_number(number));
            let shared = by_number.and_then(|it| it.shared.as_ref());
            let other = shared.map(|shared| shared.other);
            // Its number is whose it is, for a copy that it keeps itself.
            let account = match name {
                Name::Parked(_) => by_number.and_then(|it| it.account.clone()),
                _ => None,
            };
            if let Some(known) = found.iter_mut().find(|known| known.id == login.id) {
                known.names.push(name);
                known.account = known.account.take().or(account);
                known.lane.other = known.lane.other.or(other);
                continue;
            }
            let kept = kept.tokens.get(&login.id).cloned().unwrap_or_default();
            let lane = Lane {
                asked: kept.asked,
                cooling: kept.cooling,
                other,
            };
            found.push(Found {
                id: &login.id,
                login,
                names: vec![name],
                // The server's own word.
                account: kept.account.or(account),
                lane,
            });
        }
        found
    }

    /// For the log of the person whose login it is.
    pub fn describe(&self, name: &Name) -> String {
        match name {
            Name::Ordinary => match self.own.first() {
                Some((folder, _)) => format!("the login in {}", folder.display()),
                None => "the login".to_owned(),
            },
            Name::Folder(folder) => format!("the login in {}", folder.display()),
            Name::Parked(number) => format!("claude-swap's account {number}"),
        }
    }
}

/// What changes when a file does. Who may read it counts too.
fn mark(file: &Path) -> Mark {
    let about = fs::metadata(file).ok()?;
    Some((about.modified().ok(), about.len(), about.permissions()))
}
