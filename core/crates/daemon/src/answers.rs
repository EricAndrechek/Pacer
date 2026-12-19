//! The answers of the API, from what the store holds now. `core/docs/api.md` says
//! what each field means.

mod accounts;
mod limits;
mod sessions;
mod usage;

use pacer_api::{Snapshot, WindowNames, public_id};
use pacer_domain::{AccountId, Day, UtcMs, Zone};
use pacer_engine::{KnownAccounts, KnownProjects};
use pacer_ports::{Store, StoreResult};

/// What to answer from, at one moment.
pub struct Answers<'a> {
    pub store: &'a dyn Store,
    pub names: &'a WindowNames,
    pub accounts: &'a KnownAccounts,
    pub projects: &'a KnownProjects,
    pub zone: &'a Zone,
    pub now: UtcMs,
}

/// Whose use to answer about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Whose {
    Account(AccountId),
    /// What no account is known for.
    Nobody,
}

impl Whose {
    fn public(&self) -> String {
        match self {
            Self::Account(account) => public_id(account).to_owned(),
            Self::Nobody => pacer_api::UNATTRIBUTED.to_owned(),
        }
    }
}

impl Answers<'_> {
    fn today(&self) -> Day {
        self.zone.day_of(self.now)
    }

    /// `/v1/snapshot`. Without an account it is the use of all of them, with the limits
    /// of the one that is logged in.
    pub fn snapshot(&self, whose: Option<&Whose>) -> StoreResult<Snapshot> {
        let mut answer = Snapshot::new(self.now, whose.map(Whose::public));
        (answer.cost, answer.tokens) = self.costs(whose)?;
        (answer.limits, answer.data_source) = self.limits(whose)?;
        answer.session = self.running(whose)?;
        Ok(answer)
    }
}
