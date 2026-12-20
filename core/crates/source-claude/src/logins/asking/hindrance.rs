//! What keeps the server from saying the limits of an account, for whoever wonders why the
//! last reading of one is old.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hindrance {
    /// Its login is good for requests and for nothing else.
    RequestsOnly,
    /// Its login ended, and the next session renews it.
    Ended,
    /// The last question with each of its logins came to this, and until when the first of them
    /// is left alone for it. Never [`Outcome::Answered`].
    Unanswered(Outcome, Option<UtcMs>),
}

impl Asking {
    /// Of each account that has a login here, and of the logins together that nobody knows the
    /// account of. Nothing is in the way of one that can be asked about with any of its logins,
    /// nor of one that nobody has asked about yet.
    pub fn hindrances(&self, now: UtcMs) -> BTreeMap<Option<AccountId>, Option<Hindrance>> {
        let found = self.files.found(&self.kept);
        let mut accounts: BTreeMap<_, Vec<Option<Hindrance>>> = BTreeMap::new();
        for it in &found {
            let its = accounts.entry(it.account.clone()).or_default();
            its.push(self.hindrance(it, now));
        }
        let worst = |its: Vec<Option<Hindrance>>| {
            let all: Option<Vec<_>> = its.into_iter().collect();
            all?.into_iter().min_by_key(Hindrance::rank)
        };
        let accounts = accounts.into_iter();
        accounts.map(|(it, all)| (it, worst(all))).collect()
    }

    fn hindrance(&self, it: &Found, now: UtcMs) -> Option<Hindrance> {
        let token = self.kept.tokens.get(it.id);
        if !it.login.may_ask {
            return Some(Hindrance::RequestsOnly);
        }
        if token.is_some_and(|token| token.is_over) {
            return Some(Hindrance::Unanswered(Outcome::SignedOut, None));
        }
        if it.login.until.is_some_and(|until| until <= now) {
            return Some(Hindrance::Ended);
        }
        let token = token?;
        let last = token
            .last
            .filter(|last| last.outcome != Outcome::Answered)?;
        let next = token.cooling.filter(|until| *until > now);
        Some(Hindrance::Unanswered(last.outcome, next))
    }
}

impl Hindrance {
    /// Of several logins that is told of whose trouble ends by itself, and the soonest.
    fn rank(&self) -> (u8, Option<UtcMs>) {
        match self {
            Self::Unanswered(Outcome::SignedOut, _) => (2, None),
            Self::Unanswered(_, next) => (0, *next),
            Self::Ended => (1, None),
            Self::RequestsOnly => (3, None),
        }
    }
}
