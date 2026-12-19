//! Claude Code's login on a Mac, where it is no file but an item in the keychain with the
//! same text.
//!
//! To look whether a file changed costs nothing. To ask a keychain starts a program, and to
//! read an item can bring up a dialog on the screen of somebody who is at work. So only a
//! daemon reads it, when the item has another date than the one it read last, and never again
//! after a no. To be slow is no no: a daemon runs for weeks, some of them on a computer that
//! has no time for it. But a dialog that nobody answers looks the same, so one item is read
//! [`TIMES`] at most without an answer. Its date can be asked for as often as it takes.
//!
//! What was found is written down without the token ([`InKeychain`]), and commands go by that.

use std::sync::Arc;

use pacer_domain::UtcMs;
use pacer_ports::{Keychain, KeychainItem, PlatformError, Secret};
use serde::{Deserialize, Serialize};

use super::file::{self, Login, NoLogin};
use super::files::{Looks, mark};
use super::kept;
use crate::Places;

pub const SERVICE: &str = "Claude Code-credentials";

/// After no answer for the date.
const FIND_AGAIN: i64 = 60 * 1000;
/// After no answer for what is in it.
const READ_AGAIN: i64 = 10 * 60 * 1000;
/// So often is one item read that gives none.
const TIMES: u32 = 2;

/// How Claude Code calls its item. With `CLAUDE_CONFIG_DIR` each text of that has its own,
/// named by a piece of its hash (`docs/multi-account.md`). `None` where nobody can say which
/// it uses.
pub fn service(places: &Places) -> Option<String> {
    places.in_use()?;
    let given = places.config_dir.as_ref().filter(|it| !it.is_empty());
    let Some(given) = given else {
        return Some(SERVICE.to_owned());
    };
    // It first brings letters that can be written in two ways into one of them. What has none
    // but ASCII is the same before and after.
    let given = given.to_str().filter(|given| given.is_ascii())?;
    Some(format!("{SERVICE}-{}", &file::hash_of(given)[..8]))
}

/// What the daemon found in the keychain at its last look, for whoever may not look. No secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InKeychain {
    /// The item's name, or a piece of its hash where that says where somebody has something.
    item: String,
    /// Its date, where it was read.
    pub written: Option<UtcMs>,
    /// Why there is none.
    pub no_login: Option<NoLogin>,
    /// Names its token, as everywhere here.
    pub id: Option<String>,
    pub until: Option<UtcMs>,
    pub may_ask: bool,
    pub plan: Option<String>,
}

impl InKeychain {
    pub fn is_of(&self, service: &str) -> bool {
        self.item == kept::own_name(service.as_ref())
    }
}

type Found = Result<Arc<Login>, NoLogin>;

/// An item that gave no answer.
struct Unread {
    item: KeychainItem,
    times: u32,
    at: UtcMs,
    why: NoLogin,
}

impl Unread {
    fn is_due(&self, now: UtcMs) -> bool {
        self.times < TIMES && is_past(self.at, READ_AGAIN, now)
    }
}

/// A clock that was set back makes nobody wait longer.
fn is_past(at: UtcMs, pause: i64, now: UtcMs) -> bool {
    !(0..pause).contains(&(now.0 - at.0))
}

/// The login, and what it takes to know when to read it again.
#[derive(Default)]
pub struct Watched {
    service: String,
    /// Of the keychain's file, at the last look.
    mark: Looks,
    /// What was read last, and what was in it.
    read: Option<(KeychainItem, Found)>,
    /// It was read in the second of its date, or so. What is written later in that second has
    /// the same date.
    is_fresh: bool,
    /// When there was no answer for the date.
    unfound: Option<UtcMs>,
    unread: Option<Unread>,
    /// `None` while nobody may look.
    login: Option<Found>,
    /// What came of it, if there is more to say than why there is no login.
    pub refusal: Option<PlatformError>,
    /// Somebody said no. Asking again could bring up the same dialog again.
    is_over: bool,
    /// It is another than when this was last taken.
    pub is_new: bool,
}

impl Watched {
    pub fn login(&self) -> Option<&Found> {
        self.login.as_ref()
    }

    /// Whether the keychain does not say what is in it. Then nobody knows whether the login
    /// is still the one it was.
    pub fn is_closed(&self) -> bool {
        matches!(self.login, Some(Err(why)) if why.is_closed())
    }

    /// Without a keychain nobody may look.
    pub fn look(&mut self, keychain: Option<(&dyn Keychain, &str)>, now: UtcMs) {
        let Some((keychain, service)) = keychain else {
            if self.login.take().is_some() {
                (self.read, self.is_new) = (None, true);
            }
            return;
        };
        if self.is_over {
            return self.set(Err(NoLogin::Refused));
        }
        let is_first = self.login.is_none() || self.service != service;
        let mark = mark(keychain.file());
        if !is_first && !self.is_due(&mark, now) {
            return;
        }
        service.clone_into(&mut self.service);
        (self.mark, self.unfound) = (mark, None);
        match keychain.find(service) {
            Ok(Some(item)) => self.take(item, keychain, now),
            Ok(None) => {
                (self.read, self.unread) = (None, None);
                self.set(Err(NoLogin::Missing));
            }
            Err(error) => {
                self.unfound = Some(now);
                self.closed(error, 0);
            }
        }
    }

    fn is_due(&self, mark: &Looks, now: UtcMs) -> bool {
        if let Some(at) = self.unfound {
            return is_past(at, FIND_AGAIN, now);
        }
        let is_tried_again = self.unread.as_ref().is_some_and(|it| it.is_due(now));
        is_tried_again || *mark != self.mark
    }

    /// The item is there. What is in it is read if nobody knows that yet.
    fn take(&mut self, item: KeychainItem, keychain: &dyn Keychain, now: UtcMs) {
        if let Some((was, login)) = &self.read
            && *was == item
            && !self.is_fresh
        {
            return self.set(login.clone());
        }
        self.read = None;
        let unread = self.unread.take_if(|it| it.item != item || it.is_due(now));
        if let Some(it) = &self.unread {
            return self.set(Err(it.why));
        }
        match keychain.read(&item) {
            Ok(Some(text)) => {
                let login = parse(&text, item.written);
                self.is_fresh = now.0 - item.written.0 < 2000;
                self.read = Some((item, login.clone()));
                self.set(login);
            }
            Ok(None) => self.set(Err(NoLogin::Missing)),
            Err(error) => {
                let before = unread.filter(|it| it.item == item).map_or(0, |it| it.times);
                let times = before + 1;
                if let Some(why) = self.closed(error, times) {
                    let at = now;
                    self.unread = Some(Unread {
                        item,
                        times,
                        at,
                        why,
                    });
                }
            }
        }
    }

    fn set(&mut self, login: Found) {
        let is_same = match (&self.login, &login) {
            (Some(Ok(was)), Ok(is)) => Arc::ptr_eq(was, is),
            (Some(Err(was)), Err(is)) => was == is,
            _ => false,
        };
        self.is_new |= !is_same;
        if !is_explained(&login) {
            self.refusal = None;
        }
        self.login = Some(login);
    }

    /// Nobody heard what is in it, so many `times` for this item. Why, if that can be
    /// otherwise in a while.
    fn closed(&mut self, error: PlatformError, times: u32) -> Option<NoLogin> {
        let why = match error {
            PlatformError::Denied => NoLogin::Refused,
            PlatformError::Unavailable(_) => NoLogin::Locked,
            PlatformError::TooSlow if times < TIMES => NoLogin::Slow,
            PlatformError::TooSlow => NoLogin::StillSlow,
            PlatformError::Failed { .. } => NoLogin::Failed,
        };
        self.is_over = why == NoLogin::Refused;
        self.set(Err(why));
        self.refusal = is_explained(&Err(why)).then_some(error);
        (!matches!(why, NoLogin::Refused | NoLogin::Locked)).then_some(why)
    }

    /// What is to be written down, if anybody may look.
    pub fn found(&self) -> Option<InKeychain> {
        let login = self.login.as_ref()?;
        let has = login.as_ref().ok();
        Some(InKeychain {
            item: kept::own_name(self.service.as_ref()),
            written: self.read.as_ref().map(|(item, _)| item.written),
            no_login: login.as_ref().err().copied(),
            id: has.map(|login| login.mark.id.clone()),
            until: has.and_then(|login| login.until),
            may_ask: has.is_some_and(|login| login.may_ask),
            plan: has.and_then(|login| login.plan.name()),
        })
    }
}

/// Whether the keychain's own words say more than ours.
fn is_explained(login: &Found) -> bool {
    matches!(login, Err(NoLogin::Refused | NoLogin::Failed))
}

fn parse(text: &Secret, written: UtcMs) -> Result<Arc<Login>, NoLogin> {
    file::parse(text.expose().as_bytes(), surely_by(written)).map(Arc::new)
}

/// When the item was there for sure, as its date has no parts of a second. Earlier in that
/// second somebody else can have worked.
pub fn surely_by(written: UtcMs) -> UtcMs {
    UtcMs(written.0.saturating_add(999))
}
