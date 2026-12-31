//! One request to a model, and which copy of it is kept.

use std::cmp::Reverse;
use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::fact::{FactKey, Invalid, Kind, amount, in_order, named, spelled};
use crate::{
    Extras, LoginId, ModelId, ProviderId, SessionId, SourceId, Tokens, TurnId, Unit, UtcMs,
    WriterId,
};

mod settle;

pub use settle::settle;

/// The source that reads what an agent itself wrote down about its work, whatever the
/// agent. Its copy of a request is the one to complete, see [`settle`].
pub const TRANSCRIPT: &str = "transcript";

/// One call to a model. Holds only what cannot change: no cost of ours, no
/// project, no account and no local date, which are all worked out later.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub provider: ProviderId,
    pub writer: WriterId,
    /// The other stores that have it, sorted, when it was merged.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub other_writers: Vec<WriterId>,
    /// Who read it: the source, and the version of what reads that source. Each
    /// source's copy is a fact of its own. A newer reader corrects an older one.
    pub source: SourceId,
    pub reader: u32,
    pub at: UtcMs,
    #[serde(flatten)]
    pub id: RequestId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    /// Where else it was written down: a session that goes on from another begins with
    /// a copy of it. Sorted, and without `session`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub other_sessions: Vec<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<TurnId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelId>,
    /// The folder it ran in, exactly as the provider wrote it. `None` when the
    /// source does not carry one, which makes the project provisional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// The folders that other copies name, sorted, and without `folder`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub other_folders: Vec<String>,
    /// Which of the machine's logins made it, when the source can tell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<LoginId>,
    /// The version of the agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<String>,
    /// Whether the answer was complete, not a snapshot of one still arriving.
    #[serde(rename = "done")]
    pub finished: bool,
    #[serde(flatten)]
    pub tokens: Tokens,
    /// A speed or a region that has its own price, as the provider named it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    /// What the provider said this request cost. Kept beside, never instead of,
    /// the cost Pacer works out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<ReportedCost>,
    #[serde(flatten)]
    pub extras: Extras,
}

/// A cost as the provider reported it, in the provider's unit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReportedCost {
    pub amount: f64,
    pub unit: Unit,
    #[serde(flatten)]
    pub extras: Extras,
}

/// What tells one request from every other.
///
/// Every source must name a request the same way, or it counts twice. Only a
/// transcript sets the message, or a store that was filled from one (the Mac app's
/// old one): what another source takes for its id may not be the same one. Telemetry
/// that names no request is dropped and not given another id, because the transcript
/// has that request too.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestId {
    /// The provider's id. Missing on a few old or foreign records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    request: Option<String>,
    /// The id of the message it produced, when the source knows it: a handful of
    /// request ids in a real history carry two messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    message: Option<String>,
    /// Set on every model call but the last when one response took several.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    part: Option<u32>,
    /// In place of `request`, when the provider gave none: whatever tells the request
    /// from every other on each machine that reads the same record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    known_as: Option<String>,
}

impl RequestId {
    pub fn new(request: impl Into<String>, message: Option<String>) -> Self {
        Self {
            request: Some(request.into()),
            message,
            part: None,
            known_as: None,
        }
    }

    /// For a request the provider gave no id. `id` is made of nothing but what was
    /// read, so that another machine with the same record makes the same.
    pub fn known_as(id: impl Into<String>) -> Self {
        Self {
            request: None,
            message: None,
            part: None,
            known_as: Some(id.into()),
        }
    }

    #[must_use]
    pub fn part(mut self, index: u32) -> Self {
        self.part = Some(index);
        self
    }

    pub fn request(&self) -> Option<&str> {
        self.request.as_deref()
    }

    /// What it is known as without one.
    pub fn stand_in(&self) -> Option<&str> {
        self.known_as.as_deref()
    }

    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    /// Which model call of its answer it is, when it is not the last: what [`Self::part`] set.
    pub fn index(&self) -> Option<u32> {
        self.part
    }
}

impl Kind for Request {
    fn key(&self) -> FactKey {
        let (provider, source) = (self.provider.as_str(), self.source.as_str());
        let RequestId {
            request,
            message,
            part,
            known_as,
        } = &self.id;
        // No provider's id is empty, so nothing else has such a key.
        let request = request.as_deref().unwrap_or_default();
        let name = message.as_ref().or(known_as.as_ref());
        let name = name.map_or("", String::as_str);
        let key = FactKey::join(&["request", provider, source, request, name]);
        match part {
            Some(part) => key.with((*part).into()),
            None => key,
        }
    }

    fn writers(&mut self) -> Option<(&mut WriterId, &mut Vec<WriterId>)> {
        Some((&mut self.writer, &mut self.other_writers))
    }

    fn pool(&mut self, other: &mut Self) {
        pool(
            (&self.session, &mut self.other_sessions),
            (&other.session, &mut other.other_sessions),
        );
        pool(
            (&self.folder, &mut self.other_folders),
            (&other.folder, &mut other.other_folders),
        );
    }

    fn take_out_own(&mut self) {
        let Self {
            session, folder, ..
        } = self;
        self.other_sessions
            .retain(|one| session.as_ref() != Some(one));
        self.other_folders
            .retain(|one| folder.as_ref() != Some(one));
    }

    fn check(&self) -> Result<(), Invalid> {
        in_order(&self.writer, &self.other_writers)?;
        others(
            "other_sessions",
            self.session.as_ref(),
            &self.other_sessions,
        )?;
        others("other_folders", self.folder.as_ref(), &self.other_folders)?;
        named("source", self.source.as_str())?;
        let RequestId {
            request,
            message,
            part: _,
            known_as,
        } = &self.id;
        match (request, known_as) {
            (Some(request), None) => named("request", request)?,
            (None, Some(id)) if message.is_none() => named("known_as", id)?,
            _ => {
                return Err(Invalid {
                    field: "request",
                    problem: "needs either the provider's id or what it is known as",
                });
            }
        }
        if let Some(message) = message {
            named("message", message)?;
        }
        if let Some(cost) = &self.cost {
            amount("cost", Some(cost.amount))?;
            named("cost unit", cost.unit.as_str())?;
        }
        self.tokens.check()
    }

    /// A streamed answer is written down several times while it grows, and a
    /// resumed session writes old ones again. The finished copy is kept, else what
    /// the newer reader made of it, which may well be less than an older one counted,
    /// else the larger output (a later snapshot always is), else the earliest. But a copy
    /// with nothing but zeros comes after any other: a session that was forked begins with
    /// such ones, finished like the answer was, and the answer may be in no other transcript
    /// any more.
    fn beats(&self, other: &Self) -> bool {
        let rank = |copy: &Self| {
            let Self {
                tokens,
                finished,
                reader,
                at,
                ..
            } = copy;
            let has_any = !tokens.is_only_zeros();
            (has_any, *finished, *reader, tokens.output, Reverse(*at))
        };
        rank(self)
            .cmp(&rank(other))
            .then_with(|| spelled(other).cmp(&spelled(self)))
            .is_gt()
    }
}

impl Request {
    /// [`crate::Fact::key`] of it, for whoever has it and no fact made of it.
    pub fn key(&self) -> FactKey {
        Kind::key(self)
    }

    /// Every machine that has it. What is known only to one of them, the account
    /// of a login or what git said about a folder, is looked for in this order.
    pub fn writers(&self) -> impl Iterator<Item = &WriterId> {
        std::iter::once(&self.writer).chain(&self.other_writers)
    }

    /// The same for every copy of one request, whoever read it and with or without a
    /// message id: what [`settle`] must be given together.
    pub fn group(&self) -> FactKey {
        let RequestId {
            request, known_as, ..
        } = &self.id;
        let request = request.as_deref().unwrap_or_default();
        let stand_in = known_as.as_deref().unwrap_or_default();
        FactKey::join(&["request", self.provider.as_str(), request, stand_in])
    }

    /// Whether the two are copies of one fact, whatever they say.
    pub fn is_same_fact(&self, other: &Self) -> bool {
        self.id == other.id && self.source == other.source && self.provider == other.provider
    }
}

/// Gives both copies what either has seen, its own included, so that it has no say in
/// which is kept.
fn pool<T: Ord + Clone>(
    (mine, others): (&Option<T>, &mut Vec<T>),
    (theirs, their_others): (&Option<T>, &mut Vec<T>),
) {
    if mine == theirs && others.is_empty() && their_others.is_empty() {
        return;
    }
    let mut all: BTreeSet<T> = others.drain(..).chain(their_others.drain(..)).collect();
    all.extend(mine.iter().chain(theirs).cloned());
    others.extend(all);
    their_others.clone_from(others);
}

/// Checks that they are as a merge leaves them.
fn others<T: Ord>(field: &'static str, own: Option<&T>, others: &[T]) -> Result<(), Invalid> {
    if others.is_sorted_by(|a, b| a < b) && !others.iter().any(|one| Some(one) == own) {
        Ok(())
    } else {
        Err(Invalid {
            field,
            problem: "is not sorted, or repeats its own",
        })
    }
}

#[cfg(test)]
mod tests;
