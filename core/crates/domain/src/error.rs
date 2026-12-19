use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::fact::{FactKey, Invalid, Kind, named};
use crate::open::open_enum;
use crate::{Extras, ModelId, ProviderId, SessionId, SourceId, UtcMs, WindowId, WriterId};

open_enum! {
    ErrorKind {
        /// The account has used a limit up.
        LimitReached = "limit_reached",
        /// Too many requests at once; trying again soon works.
        TooFast = "too_fast",
        Overloaded = "overloaded",
        /// The login was refused.
        Login = "login",
        Failed = "failed",
    }
}

/// A request the provider refused or failed. Its message is not kept: it can
/// hold anything, and the kind and status are what Pacer uses.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderError {
    pub provider: ProviderId,
    pub writer: WriterId,
    /// Who told of it, if that is not the agent's own record. Each source's copy is a
    /// fact of its own, see [`settle_errors`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceId>,
    pub at: UtcMs,
    #[serde(rename = "error")]
    pub kind: ErrorKind,
    /// The HTTP status.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelId>,
    /// The limit that was reached, when the provider named it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<WindowId>,
    #[serde(flatten)]
    pub extras: Extras,
}

impl Kind for ProviderError {
    fn key(&self) -> FactKey {
        // A request that is tried again fails again under the same id.
        let session = self.session.as_ref().map_or("", SessionId::as_str);
        let request = self.request.as_deref().unwrap_or_default();
        let at = self.at.0.to_string();
        let mut parts = vec![
            "error",
            self.provider.as_str(),
            self.writer.as_str(),
            session,
            request,
            &at,
        ];
        // Two sources can tell of one error with the very same millisecond.
        parts.extend(self.source.as_ref().map(SourceId::as_str));
        FactKey::join(&parts)
    }

    fn check(&self) -> Result<(), Invalid> {
        let source = self.source.as_ref();
        source.map_or(Ok(()), |source| named("source", source.as_str()))?;
        named("error", self.kind.as_str())
    }
}

/// Two copies of an error that names no request are this close, as both were made when
/// it happened. Without a connection there is no id to go by.
const SAME_MS: i64 = 1_000;

/// The errors to answer with, given stored ones, oldest first and then by key. One that
/// the agent wrote down and that another source told of as well is there once, as the
/// agent wrote it, completed with what only the other copy says.
pub fn settle_errors(errors: impl IntoIterator<Item = ProviderError>) -> Vec<ProviderError> {
    let place = |error: &ProviderError| (error.at, Kind::key(error));
    let mut errors: Vec<_> = errors.into_iter().collect();
    errors.sort_by_cached_key(place);
    let (told, mut settled): (Vec<_>, Vec<_>) =
        errors.into_iter().partition(|error| error.source.is_some());
    let mut written: BTreeMap<_, Vec<usize>> = BTreeMap::new();
    for (nth, error) in settled.iter().enumerate() {
        written.entry(error.of()).or_default().push(nth);
    }
    for error in told {
        let apart = |nth: &usize| settled[*nth].at.0.abs_diff(error.at.0);
        let copies = written.get(&error.of()).into_iter().flatten();
        let copy = copies.min_by_key(|nth| apart(nth)).copied();
        let is_same = |nth: &usize| error.request.is_some() || apart(nth) <= SAME_MS.unsigned_abs();
        match copy.filter(is_same) {
            Some(nth) => settled[nth].complete(error),
            None => settled.push(error),
        }
    }
    settled.sort_by_cached_key(place);
    settled
}

impl ProviderError {
    /// What two copies of it have in common.
    fn of(&self) -> (ProviderId, WriterId, Option<SessionId>, Option<String>) {
        (
            self.provider.clone(),
            self.writer.clone(),
            self.session.clone(),
            self.request.clone(),
        )
    }

    fn complete(&mut self, told: Self) {
        self.status = self.status.or(told.status);
        self.model = self.model.take().or(told.model);
        self.window = self.window.take().or(told.window);
        self.extras.fill(&told.extras);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn error(source: Option<&str>, request: Option<&str>, at: i64) -> ProviderError {
        ProviderError {
            provider: ProviderId::new("agent"),
            writer: WriterId::new("w1"),
            source: source.map(SourceId::new),
            at: UtcMs(at),
            kind: ErrorKind::TooFast,
            status: source.map(|_| 429),
            session: Some(SessionId::new("s1")),
            request: request.map(str::to_owned),
            model: None,
            window: None,
            extras: Extras::default(),
        }
    }

    fn settled(errors: &[ProviderError]) -> Vec<(i64, bool)> {
        let there_and_back = [errors.to_vec(), errors.iter().rev().cloned().collect()];
        let [one, other] = there_and_back.map(settle_errors);
        assert_eq!(one, other);
        let told = |error: &ProviderError| (error.at.0, error.source.is_some());
        one.iter().map(told).collect()
    }

    #[test]
    fn an_error_that_two_sources_tell_of_is_one() {
        let telemetry = Some("telemetry");
        let both = [
            error(None, Some("r1"), 50),
            error(telemetry, Some("r1"), 50),
        ];
        assert_ne!(Kind::key(&both[0]), Kind::key(&both[1]));
        assert_eq!(settled(&both), [(50, false)]);
        let one = settle_errors(both);
        assert_eq!(
            (one[0].kind.as_str(), one[0].status),
            ("too_fast", Some(429))
        );

        // Tried twice under one id: the copy belongs to the nearer of them.
        let tries = [
            error(None, Some("r1"), 50),
            error(None, Some("r1"), 9_000),
            error(telemetry, Some("r1"), 8_990),
            error(telemetry, Some("r2"), 8_990),
        ];
        assert_eq!(
            settled(&tries),
            [(50, false), (8_990, true), (9_000, false)]
        );
        assert_eq!(settle_errors(tries)[2].status, Some(429));
    }

    #[test]
    fn without_a_request_it_goes_by_the_time() {
        let telemetry = Some("telemetry");
        let errors = [
            error(None, None, 1_000),
            error(telemetry, None, 1_006),
            error(telemetry, None, 5_000),
        ];
        assert_eq!(settled(&errors), [(1_000, false), (5_000, true)]);
    }
}
