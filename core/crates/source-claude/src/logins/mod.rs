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
//! put it. It is never refreshed, never written and never shown. Where it is not in a
//! file, as in a keychain, or in one that is encrypted, there is none: sessions still say
//! what they hear. The same is true of a token that somebody gave Claude Code in a
//! variable. It may not ask, and nobody looks for it.

mod answer;
mod asking;
mod file;
mod files;
mod kept;
mod plan;
mod schedule;
mod seen;
mod switcher;
mod telling;

use std::path::{Path, PathBuf};

use pacer_domain::UtcMs;

pub use asking::{Around, Asking, Round};
pub use file::NoLogin;
pub use kept::{Last, Outcome};

use crate::Places;

/// What is to be said of a login by whoever looks for trouble. Nothing here is secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginSeen {
    pub file: PathBuf,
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
    Not(NoLogin),
}

impl LoginState {
    /// What there is to say, after the name of the file.
    pub fn sentence(self) -> &'static str {
        match self {
            Self::Usable => "has a login that can ask for limits",
            Self::Ended => "has a login that ended. The next session renews it",
            Self::RequestsOnly => {
                "has a login that is good for requests only, as with `claude setup-token`, and \
                 cannot ask for limits"
            }
            Self::Not(why) => match why {
                NoLogin::Missing => "is not there",
                NoLogin::Sealed => "is encrypted by Claude Code, and Pacer does not open it",
                NoLogin::NoFile => "is no file",
                NoLogin::NotAllowed => "may not be read by this user",
                NoLogin::SignedOut => "has no login of Claude's in it",
                NoLogin::Unreadable => "is not in a form that Pacer knows",
            },
        }
    }
}

fn state(login: &Result<file::Login, NoLogin>, now: UtcMs) -> LoginState {
    match login {
        Err(why) => LoginState::Not(*why),
        Ok(login) if !login.may_ask => LoginState::RequestsOnly,
        Ok(login) if login.until.is_some_and(|until| until <= now) => LoginState::Ended,
        Ok(_) => LoginState::Usable,
    }
}

/// The logins in Claude Code's own folders, as they are now. The last is the one that it
/// uses, unless only another is there. `asked` is the file that [`Asking`] keeps.
pub fn logins(places: &Places, asked: &Path, now: UtcMs) -> Vec<LoginSeen> {
    let kept = kept::Kept::load(asked.to_owned());
    let folders = places.folders().into_iter();
    let seen = folders.map(|folder| {
        let login = file::of_folder(&folder);
        let readable = login.as_ref().ok();
        LoginSeen {
            file: folder.join(file::FILE),
            plan: readable.and_then(|login| login.plan.name()),
            until: readable.and_then(|login| login.until),
            last: readable.and_then(|login| kept.tokens.get(&login.mark.id)?.last),
            state: state(&login, now),
        }
    });
    seen.collect()
}
