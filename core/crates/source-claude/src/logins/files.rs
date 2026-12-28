//! Every login there is here: Claude Code's own, and the ones a switcher keeps.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt;
use std::fs::{self, Permissions};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use pacer_domain::{AccountId, UtcMs};

use super::asking::Around;
use super::file::{self, Login, NoLogin};
use super::held::Source;
use super::kept::Kept;
use super::keychain::{self, Watched};
use super::schedule::Lane;
use super::seen::{Switched, is_right_before};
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
    /// A copy that Pacer keeps, of a token from there.
    Held(Source),
}

/// One token, wherever it was found.
pub struct Found<'a> {
    pub id: &'a str,
    pub login: &'a Login,
    pub names: Vec<Name>,
    pub account: Option<AccountId>,
    pub lane: Lane,
}

/// Where Claude Code has a login of its own. As a person reads it, at the start of a sentence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    File(PathBuf),
    Keychain,
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::File(file) => write!(f, "{}", file.display()),
            Self::Keychain => f.write_str("Claude Code's item in the keychain"),
        }
    }
}

/// What Claude Code has for one of its folders.
pub struct Own {
    pub folder: PathBuf,
    pub place: Place,
    pub login: Result<Arc<Login>, NoLogin>,
}

pub type Looks = Option<(Option<SystemTime>, u64, Permissions, (i64, i64))>;

pub struct Files {
    pub places: Places,
    /// Where an account switcher may have its own.
    folders: [PathBuf; 2],
    /// By folder, the ordinary one first.
    pub own: Vec<Own>,
    pub keychain: Watched,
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
            keychain: Watched::default(),
            switcher: switcher::Seen::default(),
            marks: BTreeMap::new(),
            is_unsure: false,
            placed: file::placed,
        }
    }

    /// Reads all of them again if one changed. Says whether.
    pub fn look(&mut self, around: &Around) -> bool {
        self.look_into_keychain(around);
        let is_new = std::mem::take(&mut self.keychain.is_new);
        let folders = self.may_read(around);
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
        let changed = marks != self.marks || is_new;
        if !changed && !self.is_unsure {
            return false;
        }
        self.marks = marks;
        self.read(around);
        let mut own = self.own.iter();
        let half = own.any(|own| matches!(own.login, Err(NoLogin::Unreadable)));
        self.is_unsure = changed && half;
        true
    }

    /// Claude Code's own folders. None when nobody is to be asked with what is in them: then
    /// it is nobody's business.
    fn may_read(&self, around: &Around) -> Vec<PathBuf> {
        let folders = around.web.map(|_| self.places.folders());
        folders.unwrap_or_default()
    }

    fn look_into_keychain(&mut self, around: &Around) {
        let keychain = around.keychain.filter(|_| around.web.is_some());
        let service = keychain::service(&self.places);
        let keychain = keychain.zip(service.as_deref());
        self.keychain.look(keychain, around.clock.now());
    }

    pub fn read(&mut self, around: &Around) {
        self.look_into_keychain(around);
        let in_use = self.places.in_use();
        let own = self.may_read(around).into_iter().map(|folder| {
            // Claude Code looks into the file only when it has no item. On a Mac that file
            // often has nothing but the logins of MCP servers.
            let login = self.keychain.login();
            let login = login.filter(|login| !matches!(login, Err(NoLogin::Missing)));
            if let Some(login) = login.filter(|_| in_use.as_ref() == Some(&folder)) {
                return Own {
                    folder,
                    place: Place::Keychain,
                    login: login.clone(),
                };
            }
            let login = file::of_folder(&folder).map(|mut login| {
                let placed = (self.placed)(&folder);
                login.since = login.since.max(placed.unwrap_or(login.since));
                Arc::new(login)
            });
            Own {
                place: Place::File(folder.join(file::FILE)),
                folder,
                login,
            }
        });
        self.own = own.collect();
        // Claude Code uses `~/.claude`, which is the last of two, or the first that it was
        // told of. Another counts where that one has no file for it.
        let given = self.places.config_dir.as_ref();
        if given.is_none_or(|given| given.is_empty()) {
            self.own.reverse();
        }
        self.own
            .sort_by_key(|own| matches!(own.login, Err(NoLogin::Missing)));
        let mut theirs = self.folders.iter();
        let theirs = theirs.find_map(|folder| switcher::read(folder, around.zone));
        self.switcher = theirs.unwrap_or_default();
    }

    /// Whose `login` is, if the switcher has a copy of it.
    pub fn account_of(&self, login: &Login) -> Option<AccountId> {
        let mut accounts = self.switcher.accounts.iter();
        let its = accounts.find(|it| it.login.as_ref().is_ok_and(|its| its.mark.is(&login.mark)));
        its?.account.clone()
    }

    /// What the switcher's log says of the ordinary login, which is there since `since`, if it
    /// is the one that was put there last. It is when the switcher's own copy says the same:
    /// somebody can have signed in to another a second later.
    ///
    /// On a Mac that copy can be in a keychain item of the switcher's, which is not ours to
    /// read: there it puts every login that is short enough, as one is without those of MCP
    /// servers. Then it is the one that was put there right before the log says so, where the
    /// switcher still has that account for the one in use and nothing names another: the login
    /// comes first, then the number of its account, and the line last. `known`, whose the token
    /// is by what the server said.
    pub fn switched(
        &self,
        login: &Login,
        since: UtcMs,
        known: Option<&AccountId>,
        now: UtcMs,
    ) -> Option<Switched> {
        let mut switches = self.switcher.switches.iter();
        let last = switches.rfind(|it| it.at <= now)?;
        let to = self.of_number(last.to)?;
        let is_its = match &to.login {
            Ok(its) => its.mark.is(&login.mark),
            Err(_) => {
                let known = known.cloned().or_else(|| self.account_of(login));
                is_right_before(since, last.at)
                    && self.switcher.active == Some(last.to)
                    && known.is_none_or(|known| to.account == Some(known))
            }
        };
        is_its.then(|| Switched {
            account: to.account.clone(),
            at: last.at,
            is_from_its: last.is_from_its,
        })
    }

    /// A switcher's clock was as wrong as ours, and it may never write again.
    pub fn set_right(&mut self, now: UtcMs) {
        let accounts = self.switcher.accounts.iter_mut();
        for shared in accounts.filter_map(|it| it.shared.as_mut()) {
            shared.other = shared.other.set_right(now);
        }
    }

    /// How what the switcher's commands write looks now (`switcher::written_by_commands`).
    pub fn switcher_marks(&self) -> Vec<Looks> {
        let files = self
            .folders
            .iter()
            .flat_map(|it| switcher::written_by_commands(it));
        files.map(|file| mark(&file)).collect()
    }

    pub fn of_number(&self, number: u64) -> Option<&switcher::Account> {
        let mut accounts = self.switcher.accounts.iter();
        accounts.find(|account| account.number == number)
    }

    /// Every token there is, each once.
    pub fn found(&self, kept: &Kept) -> Vec<Found<'_>> {
        let own = self.own.iter().enumerate().filter_map(|(nth, own)| {
            let login: &Login = own.login.as_ref().ok()?;
            Some(match nth {
                // The switcher asks with the login in use, wherever its own copy is.
                0 => (Name::Ordinary, login, self.switcher.active),
                _ => (Name::Folder(own.folder.clone()), login, None),
            })
        });
        let parked = self.switcher.accounts.iter().filter_map(|it| {
            let login = it.login.as_ref().ok()?;
            Some((Name::Parked(it.number), login, Some(it.number)))
        });

        let mut found: Vec<Found> = vec![];
        for (name, login, number) in own.chain(parked) {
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
                Some(own) if own.place == Place::Keychain => "the login in the keychain".to_owned(),
                Some(own) => format!("the login in {}", own.folder.display()),
                None => "the login".to_owned(),
            },
            Name::Folder(folder) => format!("the login in {}", folder.display()),
            Name::Parked(number) => format!("claude-swap's account {number}"),
            Name::Held(source) => format!("the {}", source.describe()),
        }
    }
}

/// What changes when a file does, or when another comes in its place. Who may read it counts
/// too.
pub fn mark(file: &Path) -> Looks {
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
