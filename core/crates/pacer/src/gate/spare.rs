//! Work that waits for spare capacity on another login (H1 to H8 of `core/docs/gate.md`): the
//! sessions in the folders that somebody named for it (`spare.folders` of
//! `core/docs/settings.md`). A program that switches this machine's login says whether another
//! one holds a reserve; whether the login in use has room Pacer judges itself, as ever.
//!
//! It is no window of a limit and never made to look like one inside this program: what it
//! waits for has no level, no reset and no login of its own, and none of the rules for those
//! (T2, T5, T6, A1, A2) may end it. A pause of a limit that stands meanwhile is kept beneath
//! it, and is what there is to wait for once there is spare.
//!
//! Wherever anything is not known, the work waits.

use std::path::Path;

use pacer_domain::UtcMs;
use pacer_domain::gate::{Anchor, Heartbeat};
use pacer_domain::settings::{at_home, is_inside};
use pacer_platform_native::files::takes_any_case;

use super::file::{Beneath, ForSpare, Trip};
use super::known::{Session, SpareFolders};
use super::settings::EVERY_LOGIN;
use super::sight::Sight;
use super::words::{Clock, number};
use super::{Gate, rotation};

/// What a verdict on file says it waits for, where that is no limit: to a program that knows
/// only limits, as one window more.
const LABEL: &str = "spare capacity";
const IDENTITY: &str = "spare";

/// Nobody knows when there is spare. An older plugin for agents waits for as long as the
/// verdict says until a reset, and gives a pause that says none up after six hours: so this
/// says a time that is far off, anew with each look. Pacer itself goes by nothing of it.
const FAR_OFF: i64 = 7 * 86_400;

/// The work has to wait, though the login in use may have room (H2).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Held {
    /// When the switcher expects spare capacity: to be shown, and no promise.
    pub expected: Option<UtcMs>,
    /// There is some for the machine's login, and nothing is known of this session, whose
    /// login can be another. Only the answer to its first request tells.
    pub is_new: bool,
}

/// Whose limits the session's requests count for.
enum Own {
    /// The login that the machine is on.
    Machine,
    Login(String),
    /// One of its own that nobody has heard of yet.
    Unknown,
}

impl Gate<'_> {
    /// Whether this work is in a folder that somebody named (H1). Where nobody can say, as with
    /// a store that cannot be read, it is as it was at the last look, or in the verdict on file.
    ///
    /// The folder that this command was started in counts only where nothing else is known, as an
    /// agent's shell goes from one folder to another.
    pub fn is_listed(&mut self) -> bool {
        let id = self.env.get("CLAUDE_CODE_SESSION_ID");
        let listed = match self.known.spare_folders(id, self.io.now()) {
            Some(named) if named.folders.is_empty() => false,
            Some(named) => match self.says_it_is_in(&named) {
                // Its transcript can say otherwise, and nobody could look.
                said @ (None | Some(false)) if named.by_file && id.is_some() => {
                    let before = self
                        .listed
                        .or_else(|| self.is_named_on_file().then_some(true));
                    before.unwrap_or_else(|| said.is_none() && self.is_run_in(&named))
                }
                said => said.unwrap_or_else(|| self.is_run_in(&named)),
            },
            None => self.listed.unwrap_or_else(|| self.is_named_on_file()),
        };
        self.listed = Some(listed);
        listed
    }

    /// What the session says of where it is counts, each of it: any that is in a named folder
    /// is enough. `None` where it says nothing.
    fn says_it_is_in(&self, named: &SpareFolders) -> Option<bool> {
        let said = [
            self.env.get("PACE_FOLDER"),
            self.env.get("CLAUDE_PROJECT_DIR"),
        ];
        let mut own: Vec<String> = vec![];
        for said in said.into_iter().flatten() {
            own.extend(self.io.without_links(said));
            own.push(said.to_owned());
        }
        own.extend(named.began_in.clone());
        (!own.is_empty()).then(|| self.has_any(named, &own))
    }

    fn is_run_in(&self, named: &SpareFolders) -> bool {
        let folder = self.io.folder();
        folder.is_some_and(|folder| self.has_any(named, &[folder]))
    }

    fn has_any(&self, named: &SpareFolders, paths: &[String]) -> bool {
        let home = self.env.get("HOME").unwrap_or_default();
        let mut folders = named.folders.iter().map(|folder| at_home(folder, home));
        folders.any(|folder| has_one_of(&folder, paths))
    }

    /// The verdict on file is of such work: a hold, or a go that ran on spare capacity.
    fn is_named_on_file(&self) -> bool {
        let contents = self.file.read();
        contents.is_some_and(|contents| contents.latest().is_for_spare())
    }

    /// Whether this work has to wait for spare capacity (H2, H3). `is_ahead`: the login just
    /// changed, and the limits are still those of the one before (A3).
    pub fn waits_for_spare(&mut self, sight: Option<&Sight>, is_ahead: bool) -> Option<Held> {
        if !self.is_listed() {
            return None;
        }
        let now = self.io.now();
        let beat = rotation::read(self.env, now);
        // By what is known of the login itself, never by what the heartbeat says of it.
        let login = self.known.default_login(now).map(|login| login.account);
        let has_spare = |beat: &Heartbeat| beat.has_spare(now, login.as_deref());
        let Some(beat) = beat.as_ref().filter(|beat| has_spare(beat)) else {
            let next = beat.filter(|beat| beat.spare != Some(true));
            let next = next.and_then(|beat| beat.next_spare);
            return Some(Held {
                expected: next.filter(|at| *at > now),
                is_new: false,
            });
        };
        if is_ahead {
            return Some(Held::default());
        }
        let session = match sight {
            Some(sight) => sight.session.clone(),
            None => self.find_session(),
        };
        match self.own_login(&session) {
            Own::Machine => None,
            Own::Login(account) => (!beat.is_on(&account)).then(Held::default),
            Own::Unknown => Some(Held {
                expected: None,
                is_new: self.is_new(&session),
            }),
        }
    }

    /// The switcher speaks of the login that it moves. A session that keeps one of its own is
    /// held unless that is the very one, as nobody says what the others have for it (H3).
    fn own_login(&mut self, session: &Session) -> Own {
        let named = &self.settings.account;
        if !named.is_empty() && named != EVERY_LOGIN {
            return Own::Login(named.clone());
        }
        if let Some(account) = &session.account {
            return Own::Login(account.clone());
        }
        if let Some(folder) = self.env.get("CLAUDE_CONFIG_DIR") {
            return self.known.profile(folder).map_or(Own::Unknown, Own::Login);
        }
        match self.env.get("PACE_OWN_LOGIN") {
            Some(_) => Own::Unknown,
            None => Own::Machine,
        }
    }

    /// Records that the work waits, and tells it as a gate does.
    pub fn say_held(&mut self, sight: Option<&Sight>, held: &Held, beneath: Option<&Anchor>) {
        self.record_held(sight, held, beneath);
        let what = held.what(self.clock());
        self.out(&format!(
            "pace: PAUSE — {what}. Checkpoint, then run `pacer wait` in the background: it \
             resumes then."
        ));
    }

    /// `beneath` is the pause of a limit that stands meanwhile.
    pub fn record_held(&mut self, sight: Option<&Sight>, held: &Held, beneath: Option<&Anchor>) {
        let mut verdict = self.verdict("paused", sight, "");
        verdict.note = held.what(self.clock());
        verdict.trip = Some(Trip {
            label: LABEL.to_owned(),
            id: IDENTITY.to_owned(),
            account: String::new(),
            used: "null".to_owned(),
            limit: "null".to_owned(),
        });
        // No login is at a limit, and a switcher that reads these files must not take the one
        // in use for one that is.
        verdict.accounts = String::new();
        verdict.resets_in = Some(FAR_OFF);
        verdict.switch = "none";
        verdict.new_session = held.is_new;
        // Whoever waits on that file goes by the limits in it.
        verdict.room_file = None;
        verdict.for_spare = Some(ForSpare {
            waits: true,
            expected: held.expected,
            beneath: beneath.map(|held| Beneath {
                trip: Trip {
                    label: held.stop.label.clone(),
                    id: held.stop.id.clone(),
                    account: held.stop.account.clone(),
                    used: number(held.stop.percent),
                    limit: number(held.stop.limit),
                },
                resets: held.resets,
            }),
            ..self.for_spare()
        });
        self.write(&verdict, sight.map(|sight| sight.now));
    }

    /// What every verdict of such work says: where to read whether there is spare.
    pub fn for_spare(&self) -> ForSpare {
        ForSpare {
            heartbeat: rotation::path(self.env).display().to_string(),
            ..ForSpare::default()
        }
    }

    /// Whether a verdict on file is over by what the heartbeat and the setting say now (S3):
    /// one that `waited` for spare capacity and need not, or a go that ran on some that is gone.
    pub fn spare_has_changed(&mut self, waited: bool) -> bool {
        self.waits_for_spare(None, false).is_some() != waited
    }
}

impl Held {
    /// Without a capital and without an end, for the middle of a line.
    pub fn what(&self, clock: Clock<'_>) -> String {
        let expected = self.expected.map(|at| clock.at(at));
        let expected = expected.map(|at| format!(", expected around {at}"));
        format!(
            "work in this folder waits until there is {LABEL} on another login{}",
            expected.unwrap_or_default()
        )
    }
}

/// Whether one of `paths` is in `folder`, as it is said or where its links lead, and in any case
/// where the disk takes any. The disk is asked only where the words alone do not say so.
fn has_one_of(folder: &str, paths: &[String]) -> bool {
    let has = |folder: &str, any_case| paths.iter().any(|path| is_inside(path, folder, any_case));
    if has(folder, false) {
        return true;
    }
    let real = std::fs::canonicalize(folder).ok();
    let real = real.and_then(|real| real.into_os_string().into_string().ok());
    let mut both = [Some(folder), real.as_deref()].into_iter().flatten();
    both.any(|folder| has(folder, false) || has(folder, true) && takes_any_case(Path::new(folder)))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    /// H1: the words, then where links lead, and the case that the disk goes by.
    #[test]
    fn a_folder_is_found_through_its_links_and_by_the_case_of_its_disk() {
        let base = std::env::temp_dir().join(format!("pacer-spare-{}", std::process::id()));
        let base = {
            fs::create_dir_all(base.join("Work/acme/app")).unwrap();
            fs::create_dir_all(base.join("Work/acmes")).unwrap();
            fs::canonicalize(&base).unwrap()
        };
        std::os::unix::fs::symlink(base.join("Work"), base.join("link")).unwrap();
        let at = |inside: &str| base.join(inside).display().to_string();
        let has = |folder: &str, path: &str| has_one_of(&at(folder), &[at(path)]);
        assert!(has("Work/acme", "Work/acme/app"));
        assert!(!has("Work/acme", "Work/acmes"));
        // Named through a link, and the session says where it really is.
        assert!(has("link/acme", "Work/acme/app"));
        assert!(!has("link/acme", "Work/globex"));
        // One that is not there is still a name.
        assert!(has("Work/gone", "Work/gone/app"));
        assert!(!has("Work/gone", "Work/acme"));
        let any_case = takes_any_case(&base);
        assert_eq!(has("work/ACME", "Work/acme/app"), any_case);
        assert_eq!(fs::metadata(base.join("work/ACME")).is_ok(), any_case);
        fs::remove_dir_all(base).unwrap();
    }
}
