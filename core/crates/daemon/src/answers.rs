//! The answers of the API, from what the store holds now. `core/docs/api.md` says
//! what each field means.

mod accounts;
mod alerts;
mod asked;
mod compared;
mod cycles;
mod early;
mod forecast;
mod limits;
mod live;
mod metrics;
pub(crate) mod question;
mod room;
mod sessions;
mod set_up;
mod spend;
mod subfolders;
mod understood;
mod usage;
mod widgets;

use pacer_api::{Snapshot, WindowNames, public_id};
use pacer_domain::{AccountId, Day, LimitReading, LoginEnd, Switcher, UtcMs, Zone};
use pacer_ports::{Store, StoreResult};

use crate::keep::Keep;
use crate::online::LimitsOnline;
pub use accounts::Programs;
pub use early::{Watched, forget_since};
pub use forecast::Compare;
pub(crate) use room::Judged;
pub use widgets::{Filled, Past};

/// What to answer from, at one moment.
pub struct Answers<'a> {
    pub store: &'a dyn Store,
    pub names: &'a WindowNames,
    pub keep: &'a Keep,
    pub zone: &'a Zone,
    pub now: UtcMs,
    /// For how many seconds a change has been waiting to be taken in, if anyone knows.
    pub lag: Option<i64>,
    pub online: &'a LimitsOnline,
    /// What was heard last of limits that did not move since, and so is not in the store.
    pub said_again: &'a [LimitReading],
    /// Of this Pacer.
    pub version: &'a str,
    /// Asks the program that switches between accounts, if there is one.
    pub switcher: &'a dyn Fn() -> Switcher,
    /// When each account's login ends, as whoever asks for limits said last. `None` while
    /// nothing is said of them.
    pub logins: Option<&'a [LoginEnd]>,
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
        answer.overage_usd = self.overage_usd(self.limited(whose)?.as_ref())?;
        answer.data_source.ingest_lag_seconds = self.lag;
        answer.data_source.understood = self.understood(None)?;
        answer.session = self.running(whose)?;
        Ok(answer)
    }
}

#[cfg(test)]
mod tests;
