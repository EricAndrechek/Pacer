use serde::{Deserialize, Serialize};

use crate::fact::{FactKey, Invalid, Kind, amount, bounded, in_order, moment, named, spelled};
use crate::{
    AccountId, Extras, ModelId, ProviderId, ReportedCost, Request, SessionId, SourceId, Tokens,
    TurnId, UtcMs, WriterId,
};

/// Usage known only as a total: of a session, a turn, or a stretch of time such
/// as a provider's billing day. It stands in for requests Pacer never saw and is
/// never added to requests it covers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageTotal {
    pub provider: ProviderId,
    pub writer: WriterId,
    /// See [`Request::other_writers`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub other_writers: Vec<WriterId>,
    /// See [`Request::source`].
    pub source: SourceId,
    pub reader: u32,
    /// When the provider said it. A later total of the same work replaces it.
    pub at: UtcMs,
    /// What it covers: everything that matches each of these that is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<TurnId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<UtcMs>,
    /// Up to, not including.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<UtcMs>,
    /// The account it is for, on every machine. `None`: this machine's work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requests: Option<u64>,
    #[serde(flatten)]
    pub tokens: Tokens,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<ReportedCost>,
    /// Off for one that is kept to be held against the requests and is in no sum,
    /// whether or not any of them is known: an agent's own account of a session, say,
    /// which has work in it that the agent writes down nowhere else.
    #[serde(default = "on", skip_serializing_if = "is_on")]
    pub counted: bool,
    #[serde(flatten)]
    pub extras: Extras,
}

fn on() -> bool {
    true
}

fn is_on(counted: &bool) -> bool {
    *counted
}

impl UsageTotal {
    /// The moment its usage is counted at.
    pub fn counted_at(&self) -> UtcMs {
        self.from.unwrap_or(self.at)
    }

    /// Whether `request`, which belonged to `account`, is part of this total. One
    /// such request is enough to leave the total out of every sum. A request
    /// whose account or model is unknown may be part of it, so it counts as one:
    /// showing too little beats counting work twice.
    pub fn covers(&self, request: &Request, account: Option<&AccountId>) -> bool {
        fn agree<T: PartialEq>(mine: Option<&T>, theirs: Option<&T>) -> bool {
            mine.is_none() || theirs.is_none() || mine == theirs
        }
        self.provider == request.provider
            && (self.account.is_some() || request.writers().any(|writer| *writer == self.writer))
            && agree(self.account.as_ref(), account)
            && agree(self.model.as_ref(), request.model.as_ref())
            && (self.session.is_none() || self.session == request.session)
            && (self.turn.is_none() || self.turn == request.turn)
            && self.from.is_none_or(|from| from <= request.at)
            && self.to.is_none_or(|to| request.at < to)
    }
}

impl Kind for UsageTotal {
    fn key(&self) -> FactKey {
        let time = |at: Option<UtcMs>| at.map(|at| at.0.to_string()).unwrap_or_default();
        let (owner, id) = match &self.account {
            Some(account) => ("account", account.as_str()),
            None => ("writer", self.writer.as_str()),
        };
        FactKey::join(&[
            "total",
            self.provider.as_str(),
            self.source.as_str(),
            owner,
            id,
            self.session.as_ref().map_or("", SessionId::as_str),
            self.turn.as_ref().map_or("", TurnId::as_str),
            &time(self.from),
            &time(self.to),
            self.model.as_ref().map_or("", ModelId::as_str),
        ])
    }

    fn writers(&mut self) -> Option<(&mut WriterId, &mut Vec<WriterId>)> {
        Some((&mut self.writer, &mut self.other_writers))
    }

    fn check(&self) -> Result<(), Invalid> {
        in_order(&self.writer, &self.other_writers)?;
        named("source", self.source.as_str())?;
        if self.session.is_none()
            && self.turn.is_none()
            && (self.from.is_none() || self.to.is_none())
        {
            return Err(Invalid {
                field: "total",
                problem: "does not say what it covers",
            });
        }
        for at in [self.from, self.to].into_iter().flatten() {
            moment("from or to", at)?;
        }
        if let Some(cost) = &self.cost {
            amount("cost", Some(cost.amount))?;
            named("cost unit", cost.unit.as_str())?;
        }
        bounded("requests", self.requests)?;
        self.tokens.check()
    }

    /// A sum grows, so the later one is kept. Of two that say the same time, what the
    /// newer reader made of it, then the larger.
    fn beats(&self, other: &Self) -> bool {
        let rank = |total: &Self| (total.at, total.reader, total.tokens.output);
        rank(self)
            .cmp(&rank(other))
            .then_with(|| spelled(other).cmp(&spelled(self)))
            .is_gt()
    }
}
