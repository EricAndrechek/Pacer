//! Claude Code's login on a Mac, where it is no file but an item in the keychain with the
//! same text.
//!
//! To look whether a file changed costs nothing. To ask a keychain starts a program, and can
//! bring up a dialog on the screen of somebody who is at work. So only a daemon reads it,
//! when the item has another date than the one it read last, and never again after a no.
//! What it found is written down without the token ([`InKeychain`]), and commands go by that.

use std::sync::Arc;

use pacer_domain::UtcMs;
use pacer_ports::{Keychain, KeychainItem, PlatformError, Secret};
use serde::{Deserialize, Serialize};

use super::file::{self, Login, NoLogin};
use super::files::{Looks, mark};
use super::kept;
use crate::Places;

pub const SERVICE: &str = "Claude Code-credentials";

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

/// The login, and what it takes to know when to read it again.
#[derive(Default)]
pub struct Watched {
    service: String,
    /// Of the keychain's file, at the last look.
    mark: Looks,
    /// What was read last.
    item: Option<KeychainItem>,
    /// It was read in the second of its date, or so. What is written later in that second has
    /// the same date.
    is_fresh: bool,
    /// `None` while nobody may look.
    login: Option<Result<Arc<Login>, NoLogin>>,
    /// What came of it, if it was a no.
    pub refusal: Option<PlatformError>,
    /// Somebody said no. Asking again could bring up the same dialog again.
    is_over: bool,
    /// It is another than when this was last taken.
    pub is_new: bool,
}

impl Watched {
    pub fn login(&self) -> Option<&Result<Arc<Login>, NoLogin>> {
        self.login.as_ref()
    }

    /// Whether the keychain would say what is in it. If not, nobody knows whether the login
    /// is still the one it was.
    pub fn is_closed(&self) -> bool {
        matches!(self.login, Some(Err(NoLogin::Locked | NoLogin::Refused)))
    }

    /// Without a keychain nobody may look.
    pub fn look(&mut self, keychain: Option<(&dyn Keychain, &str)>, now: UtcMs) {
        let Some((keychain, service)) = keychain else {
            if self.login.take().is_some() {
                (self.item, self.refusal, self.is_new) = (None, None, true);
            }
            return;
        };
        let is_first = self.login.is_none() || self.service != service;
        if self.is_over {
            self.login = Some(Err(NoLogin::Refused));
            self.is_new |= is_first;
            return;
        }
        let mark = mark(keychain.file());
        if !is_first && mark == self.mark {
            return;
        }
        service.clone_into(&mut self.service);
        self.mark = mark;
        let was = self.item.take().filter(|_| !is_first);
        let item = match keychain.find(service) {
            Ok(Some(item)) => item,
            Ok(None) => return self.set(Err(NoLogin::Missing)),
            Err(error) => return self.refused(error),
        };
        if was.as_ref() == Some(&item) && !self.is_fresh {
            self.item = was;
            return;
        }
        match keychain.read(&item) {
            Ok(Some(text)) => {
                self.set(parse(&text, item.written));
                self.is_fresh = now.0 - item.written.0 < 2000;
                self.item = Some(item);
            }
            Ok(None) => self.set(Err(NoLogin::Missing)),
            Err(error) => self.refused(error),
        }
    }

    fn set(&mut self, login: Result<Arc<Login>, NoLogin>) {
        (self.login, self.refusal, self.is_new) = (Some(login), None, true);
    }

    fn refused(&mut self, error: PlatformError) {
        self.is_over = !matches!(error, PlatformError::Unavailable(_));
        self.set(Err(match self.is_over {
            true => NoLogin::Refused,
            false => NoLogin::Locked,
        }));
        self.refusal = self.is_over.then_some(error);
    }

    /// What is to be written down, if anybody may look.
    pub fn found(&self) -> Option<InKeychain> {
        let login = self.login.as_ref()?;
        let has = login.as_ref().ok();
        Some(InKeychain {
            item: kept::own_name(self.service.as_ref()),
            written: self.item.as_ref().map(|item| item.written),
            no_login: login.as_ref().err().copied(),
            id: has.map(|login| login.mark.id.clone()),
            until: has.and_then(|login| login.until),
            may_ask: has.is_some_and(|login| login.may_ask),
            plan: has.and_then(|login| login.plan.name()),
        })
    }
}

fn parse(text: &Secret, written: UtcMs) -> Result<Arc<Login>, NoLogin> {
    file::parse(text.expose().as_bytes(), surely_by(written)).map(Arc::new)
}

/// When the item was there for sure, as its date has no parts of a second. Earlier in that
/// second somebody else can have worked.
pub fn surely_by(written: UtcMs) -> UtcMs {
    UtcMs(written.0.saturating_add(999))
}
