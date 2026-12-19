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
use super::seen::{AT_ONCE_MS, Switched};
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

type Looks = Option<(Option<SystemTime>, u64, Permissions, (i64, i64))>;

pub struct Files {
    pub places: Places,
    /// Where an account switcher may have its own.
    folders: [PathBuf; 2],
    /// By folder, the ordinary one first.
    pub own: Vec<(PathBuf, Result<Login, NoLogin>)>,
    pub switcher: switcher::Seen,
    /// Of everything that was looked at, to look again when something changes.
    marks: BTreeMap<PathBuf, Looks>,
    /// One was half written, perhaps, and may look no different when it is done. It is
    /// read once more.
    pub is_unsure: bool,
    /// [`file::placed`], but in tests, whose clock is not the system's.
    pub placed: fn(&Path) -> Option<UtcMs>,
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
            placed: file::placed,
        }
    }

    /// Reads all of them again if one changed. Says whether. Claude Code's own only if they
    /// `may_be_read`: when nobody is to be asked with them, they are nobody's business.
    pub fn look(&mut self, may_be_read: bool, zone: &Zone) -> bool {
        let mut folders = self.places.folders();
        folders.retain(|_| may_be_read);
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
        self.read(may_be_read, zone);
        let mut own = self.own.iter();
        let half = own.any(|(_, login)| matches!(login, Err(NoLogin::Unreadable)));
        self.is_unsure = changed && half;
        true
    }

    pub fn read(&mut self, may_be_read: bool, zone: &Zone) {
        let folders = self.places.folders().into_iter();
        let folders = folders.filter(|_| may_be_read);
        self.own = folders
            .map(|folder| {
                let mut login = file::of_folder(&folder);
                if let Ok(login) = &mut login {
                    login.since = login
                        .since
                        .max((self.placed)(&folder).unwrap_or(login.since));
                }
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
    }

    /// Whose `login` is, if the switcher has a copy of it.
    pub fn account_of(&self, login: &Login) -> Option<AccountId> {
        let mut accounts = self.switcher.accounts.iter();
        let its = accounts.find(|it| it.login.as_ref().is_ok_and(|its| its.mark.is(&login.mark)));
        its?.account.clone()
    }

    /// What the switcher's log says of the ordinary login, if it is the one that was put
    /// there last, and no other that somebody signed in to since.
    pub fn switched(&self, login: &Login, now: UtcMs) -> Option<Switched> {
        let mut switches = self.switcher.switches.iter();
        let last = switches.rfind(|it| it.at <= now)?;
        let to = self.of_number(last.to)?;
        let is_its = to.login.as_ref().is_ok_and(|its| its.mark.is(&login.mark));
        let is_then = (login.since.0 - last.at.0).abs() <= AT_ONCE_MS;
        (is_its || is_then).then(|| Switched {
            account: to.account.clone(),
            at: last.at,
        })
    }

    /// A switcher's clock was as wrong as ours, and it may never write again.
    pub fn set_right(&mut self, now: UtcMs) {
        let accounts = self.switcher.accounts.iter_mut();
        for shared in accounts.filter_map(|it| it.shared.as_mut()) {
            shared.other = shared.other.set_right(now);
        }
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
            if let Some(known) = found.iter_mut().find(|known| known.id == login.mark.id) {
                known.names.push(name);
                known.account = known.account.take().or(account);
                known.lane.other = known.lane.other.or(other);
                continue;
            }
            let kept = kept.tokens.get(&login.mark.id).cloned().unwrap_or_default();
            let lane = Lane {
                asked: kept.asked,
                cooling: kept.cooling,
                other,
            };
            found.push(Found {
                id: &login.mark.id,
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

/// What changes when a file does, or when another comes in its place. Who may read it counts
/// too.
fn mark(file: &Path) -> Looks {
    let about = fs::metadata(file).ok()?;
    #[cfg(unix)]
    let changed = {
        use std::os::unix::fs::MetadataExt;
        (about.ctime(), about.ctime_nsec())
    };
    #[cfg(not(unix))]
    let changed = (0, 0);
    let (written, length) = (about.modified().ok(), about.len());
    Some((written, length, about.permissions(), changed))
}
