//! Claude Code's login in the keychain, on a Mac.

use pacer_source_claude::{LoginSeen, LoginState, NoLogin, Place};

use super::Check;
use crate::online::KeychainUse;

const ABOUT: &str = "keychain";

/// One line. `logins` are those that were looked at, which is none while limits are off.
pub fn check(reads: KeychainUse, logins: Option<&[LoginSeen]>) -> Check {
    let logins = match (reads, logins) {
        (KeychainUse::On, Some(logins)) => logins,
        (KeychainUse::On, None) => {
            return Check::note(ABOUT, "On, and not read while limits are off.");
        }
        (KeychainUse::Off, _) => {
            return Check::note(
                ABOUT,
                "Off: Claude Code's login in it is not read. `pacer online` says why.",
            );
        }
        (KeychainUse::OtherHome, _) => {
            return Check::note(
                ABOUT,
                "On, and not read: HOME is not the home folder of this account.",
            );
        }
        (KeychainUse::NoName, _) => {
            return Check::note(
                ABOUT,
                "On, and not read: with this CLAUDE_CONFIG_DIR nobody can say which item is Claude \
                 Code's.",
            );
        }
    };
    let Some(login) = logins.iter().find(|login| login.place == Place::Keychain) else {
        return Check::note(ABOUT, "On. It has no item of Claude Code's.");
    };
    let text = format!("On. {} {}.", login.place, login.state.sentence());
    match login.state {
        LoginState::Usable => Check::ok(ABOUT, text),
        LoginState::Not(NoLogin::Refused) => Check::todo(ABOUT, format!("{text} Start it again.")),
        _ => Check::note(ABOUT, text),
    }
}

#[cfg(test)]
mod tests {
    use super::super::State;
    use super::*;

    #[test]
    fn one_line_says_how_it_stands() {
        let seen = |state| {
            [LoginSeen {
                place: Place::Keychain,
                state,
                plan: None,
                until: None,
                last: None,
            }]
        };
        let of = |state| check(KeychainUse::On, Some(&seen(state)));
        let usable = of(LoginState::Usable);
        assert_eq!(usable.state, State::Ok);
        assert_eq!(
            usable.text,
            "On. Claude Code's item in the keychain has a login that can ask for limits."
        );
        assert_eq!(of(LoginState::NotLooked).state, State::Note);
        let refused = of(LoginState::Not(NoLogin::Refused));
        assert_eq!(refused.state, State::Todo);
        assert!(refused.text.contains("not given to Pacer"));
        assert!(check(KeychainUse::On, Some(&[])).text.contains("no item"));
        for (reads, logins) in [
            (KeychainUse::Off, None),
            (KeychainUse::OtherHome, None),
            (KeychainUse::NoName, None),
            (KeychainUse::On, None),
        ] {
            assert_eq!(check(reads, logins).state, State::Note);
        }
    }
}
