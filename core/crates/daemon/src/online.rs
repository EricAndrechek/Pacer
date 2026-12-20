//! How it stands with asking for limits. Nothing of it is in the store: it is about this
//! computer, and over when the daemon is.

use std::collections::BTreeMap;

use pacer_api::{Trouble, Why};
use pacer_domain::AccountId;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum LimitsOnline {
    /// Nobody said it yet.
    #[default]
    Unknown,
    Off,
    /// The accounts with a login here, and what is in the way of each. `None` is for logins of
    /// whom nobody knows whose they are.
    Of(BTreeMap<Option<AccountId>, Option<Trouble>>),
}

impl LimitsOnline {
    /// Why the server does not say how full the limits of `account` are. Without one it is
    /// about whoever is signed in, as far as nobody knows who that is.
    pub fn trouble(&self, account: Option<&AccountId>) -> Option<Trouble> {
        let logins = match self {
            Self::Unknown => return None,
            Self::Off => return Some(Why::Off.into()),
            Self::Of(logins) => logins,
        };
        // It can be the account of a login that nobody has a name for.
        let its = logins.get(&account.cloned()).or_else(|| logins.get(&None));
        match its {
            Some(trouble) => *trouble,
            // Somebody is known for each, and whoever is signed in is one of them.
            None if account.is_none() && !logins.is_empty() => None,
            None => Some(Why::NoLogin.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_account_without_a_login_is_told_from_one_whose_login_works() {
        let id = |name| Some(AccountId::in_realm("acme.com", name));
        let [acme, globex, initech] = ["acme", "globex", "initech"].map(id);
        let [refused, no_network, no_login, off] =
            [Why::Refused, Why::NoNetwork, Why::NoLogin, Why::Off].map(|why| Some(why.into()));
        let logins = [(acme.clone(), None), (globex.clone(), refused)];
        let mut online = LimitsOnline::Of(logins.into());
        assert_eq!(online.trouble(acme.as_ref()), None);
        assert_eq!(online.trouble(globex.as_ref()), refused);
        assert_eq!(online.trouble(initech.as_ref()), no_login);
        assert_eq!(online.trouble(None), None);
        if let LimitsOnline::Of(logins) = &mut online {
            logins.insert(None, no_network);
        }
        assert_eq!(online.trouble(initech.as_ref()), no_network);
        assert_eq!(online.trouble(None), no_network);
        assert_eq!(LimitsOnline::Of(BTreeMap::new()).trouble(None), no_login);
        assert_eq!(LimitsOnline::Off.trouble(acme.as_ref()), off);
        assert_eq!(LimitsOnline::Unknown.trouble(acme.as_ref()), None);
    }
}
