//! The logins of Claude Code on this computer, whose they are, and how much of their
//! limits is used.
//!
//! A session on this computer says what its own account has used. The server knows it of
//! every login, whoever uses it and wherever, and can be asked with a login's token:
//! `docs/oauth-usage-endpoint.md`. [`Asking`] does, and only a daemon has one: the server
//! allows a question every five minutes, which a command that somebody runs in a loop
//! would use up at once.
//!
//! A login is read from where Claude Code ([`file`]) or an account switcher ([`switcher`])
//! put it: in a file, or on a Mac in the [`keychain`], if somebody wants that. It is never
//! refreshed, never written and never shown. Where it is somewhere else, as in a keyring, or
//! encrypted, there is none: sessions still say what they hear. The same is true of a token
//! that somebody gave Claude Code in a variable. It may not ask, and nobody reads it: the
//! agents' plugin looks whether there is one.

mod answer;
mod asking;
mod desktop;
mod file;
mod files;
mod held;
mod kept;
mod keychain;
pub mod mac;
mod plan;
mod schedule;
mod seen;
mod switcher;
mod telling;

use std::path::Path;

use pacer_domain::{AccountId, UtcMs};
use pacer_ports::Keychain;

pub use asking::{
    Added, Around, Asking, Checked, DesktopKey, Hindrance, Removed, Round, TokenRow, check,
    id_of_token,
};
pub use desktop::SERVICE as DESKTOP_KEY;
pub use file::NoLogin;
pub use files::Place;
pub use held::Source as TokenSource;
pub use kept::{Last, Outcome};
pub use keychain::service as keychain_item;
pub use switcher::now as switcher_now;

use crate::Places;

/// What is to be said of a login by whoever looks for trouble. Nothing here is secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginSeen {
    pub place: Place,
    pub state: LoginState,
    pub plan: Option<String>,
    /// Until when its token is good. Claude Code renews it while it is used.
    pub until: Option<UtcMs>,
    /// What came of the last question with it.
    pub last: Option<Last>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginState {
    /// The server can be asked with it.
    Usable,
    /// Its token is too old. The next session renews it.
    Ended,
    /// It is good for requests and for nothing else, as with `claude setup-token`.
    RequestsOnly,
    /// No daemon has looked into the keychain yet.
    NotLooked,
    Not(NoLogin),
}

impl LoginState {
    /// What there is to say, after the name of the place.
    pub fn sentence(self) -> &'static str {
        match self {
            Self::Usable => "has a login that can ask for limits",
            Self::Ended => "has a login that ended. The next session renews it",
            Self::RequestsOnly => {
                "has a login that is good for requests only, as with `claude setup-token`, and \
                 cannot ask for limits"
            }
            Self::NotLooked => "was not looked at yet. The daemon does that",
            Self::Not(why) => match why {
                NoLogin::Missing => "is not there",
                NoLogin::Sealed => "is encrypted by Claude Code, and Pacer does not open it",
                NoLogin::NoFile => "is no file",
                NoLogin::NotAllowed => "may not be read by this user",
                NoLogin::SignedOut => "has no login of Claude's in it",
                NoLogin::Unreadable => "is not in a form that Pacer knows",
                NoLogin::Locked => {
                    "is locked. Pacer looks again when something in the keychain changes"
                }
                NoLogin::Refused => {
                    "was not given to Pacer, which asks for it once each time that the daemon starts"
                }
                NoLogin::Slow => "took too long to read. Pacer tries again in some minutes",
                NoLogin::StillSlow => {
                    "took too long to read, also the second time. Pacer tries again when Claude \
                     Code renews it, or when the daemon starts again"
                }
                NoLogin::Failed => "could not be read. Pacer tries again later",
            },
        }
    }
}

fn state(login: Result<&file::Login, NoLogin>, now: UtcMs) -> LoginState {
    match login {
        Err(why) => LoginState::Not(why),
        Ok(login) => state_of(login.may_ask, login.until, now),
    }
}

fn state_of(may_ask: bool, until: Option<UtcMs>, now: UtcMs) -> LoginState {
    match until {
        _ if !may_ask => LoginState::RequestsOnly,
        Some(until) if until <= now => LoginState::Ended,
        _ => LoginState::Usable,
    }
}

/// The logins in Claude Code's own folders, as they are now. The last is the one that it
/// uses, unless only another is there. `asked` is the file that [`Asking`] keeps.
///
/// What is in a keychain is as the daemon saw it last, if it `may_look` there: a command
/// must not be what brings up a dialog.
pub fn logins(places: &Places, may_look: bool, asked: &Path, now: UtcMs) -> Vec<LoginSeen> {
    let kept = kept::Kept::load(asked.to_owned());
    let last = |id: &str| kept.tokens.get(id)?.last;
    let in_use = places.in_use();
    let service = keychain::service(places).filter(|_| may_look);
    let folders = places.folders().into_iter();
    let seen = folders.map(|folder| {
        if let Some(service) = service
            .as_ref()
            .filter(|_| in_use.as_ref() == Some(&folder))
        {
            let seen = kept.keychain.as_ref().filter(|seen| seen.is_of(service));
            if seen.is_none_or(|seen| seen.no_login != Some(NoLogin::Missing)) {
                return LoginSeen {
                    place: Place::Keychain,
                    plan: seen.and_then(|seen| seen.plan.clone()),
                    until: seen.and_then(|seen| seen.until),
                    last: seen.and_then(|seen| last(seen.id.as_ref()?)),
                    state: seen.map_or(LoginState::NotLooked, |seen| match seen.no_login {
                        Some(why) => LoginState::Not(why),
                        None => state_of(seen.may_ask, seen.until, now),
                    }),
                };
            }
        }
        let login = file::of_folder(&folder);
        let readable = login.as_ref().ok();
        LoginSeen {
            place: Place::File(folder.join(file::FILE)),
            plan: readable.and_then(|login| login.plan.name()),
            until: readable.and_then(|login| login.until),
            last: readable.and_then(|login| last(&login.mark.id)),
            state: state(login.as_ref().map_err(|why| *why), now),
        }
    });
    seen.collect()
}

/// Whose login Claude Code found in its folder at `at`. Only where that is sure: the login
/// that is there now is one that the daemon has heard the name of, and nothing else can have
/// been there at `at`. `asked` is the file that [`Asking`] keeps. Of a `keychain` only the
/// date of the item is asked, and only where the daemon was told what is in it, so that no
/// command is what brings up a dialog.
pub fn signed_in_at(
    places: &Places,
    keychain: Option<&dyn Keychain>,
    asked: &Path,
    at: UtcMs,
) -> Option<AccountId> {
    let folder = places.in_use()?;
    let kept = kept::Kept::load(asked.to_owned());
    if let Some(keychain) = keychain {
        let service = keychain::service(places)?;
        let known = kept.keychain.as_ref().filter(|it| it.is_of(&service))?;
        if known.no_login.is_some_and(NoLogin::is_closed) {
            return None;
        }
        if let Some(item) = keychain.find(&service).ok()? {
            let id = known.id.as_deref()?;
            let seen = kept.own.get(kept::ORDINARY).filter(|seen| seen.is_of(id));
            let account = kept.tokens.get(id).and_then(|it| it.account.clone());
            let account = account.or_else(|| seen?.account.clone());
            let is_older = keychain::surely_by(item.written) <= at;
            let was_there = is_older || seen.is_some_and(|seen| seen.was_there(at));
            return account.filter(|_| was_there && known.written == Some(item.written));
        }
    }
    if folder.join(file::SEALED).exists() {
        return None; // that one is in use, and is not read
    }
    let login = file::of_folder(&folder).ok()?;
    let token = kept.tokens.get(&login.mark.id);
    let seen = kept.seen_in(&folder).filter(|seen| seen.is(&login));
    let written = file::placed(&folder).map_or(login.since, |placed| placed.max(login.since));
    let was_there = written <= at || seen.is_some_and(|seen| seen.was_there(at));
    let account = token.and_then(|token| token.account.clone());
    let account = account.or_else(|| seen?.account.clone());
    account.filter(|_| was_there)
}
