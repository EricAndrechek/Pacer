//! The login that Claude Code keeps in the keychain of a Mac: whether it is read, and what
//! there is to say of that. Nowhere else is any of this mentioned.

use std::ffi::OsString;
use std::path::Path;

use pacer_platform_native::Locations;
use pacer_platform_native::keychain::{LoginKeychain, NoKeychain};
use pacer_ports::Store;
use pacer_source_claude::keychain_item;

use super::Thing;
use crate::open::places;

/// The keychain of whoever has this home folder.
pub fn of(home: &Path) -> Result<LoginKeychain, NoKeychain> {
    match stand_in() {
        Some(program) => Ok(LoginKeychain::stand_in(program.as_ref(), home)),
        None => LoginKeychain::of(home),
    }
}

/// What a test has in place of the system's program. Never in a build that anybody gets:
/// there the code for it is missing.
fn stand_in() -> Option<OsString> {
    let is_for_tests = cfg!(any(debug_assertions, pacer_trial));
    is_for_tests.then(|| std::env::var_os("PACER_TEST_KEYCHAIN"))?
}

/// Whether this is a computer that has one.
pub fn is_here() -> bool {
    cfg!(target_os = "macos") || stand_in().is_some()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeychainUse {
    Off,
    /// On, and the keychain is not that of the home folder in use.
    OtherHome,
    /// On, and nobody can say which item is Claude Code's.
    NoName,
    On,
}

impl KeychainUse {
    /// `None` where there is nothing to say. `store` is one that is there.
    pub fn find(here: &Locations, store: Option<&dyn Store>) -> Option<Self> {
        if !is_here() {
            return None;
        }
        let is_on = store.is_some_and(|store| Thing::Keychain.is_on(store));
        Some(match is_on.then(|| of(&here.home)) {
            None => Self::Off,
            Some(Err(_)) => Self::OtherHome,
            Some(Ok(_)) if keychain_item(&places(here)).is_none() => Self::NoName,
            Some(Ok(_)) => Self::On,
        })
    }

    pub fn sentence(self) -> &'static str {
        match self {
            Self::Off => {
                "off, because the Mac app asks with the login that is there, and Anthropic \
                 refuses one that two programs ask with."
            }
            Self::OtherHome => {
                "on, and not read: HOME is not the home folder of this account, whose keychain \
                 it is."
            }
            Self::NoName => {
                "on, and not read: with this CLAUDE_CONFIG_DIR nobody can say which item in it is \
                 Claude Code's."
            }
            Self::On => {
                "on. If the Mac app asks with the login that is there too, Anthropic refuses both."
            }
        }
    }
}
