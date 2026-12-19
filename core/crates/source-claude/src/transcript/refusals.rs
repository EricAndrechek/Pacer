//! Requests that Anthropic refused or failed, as Claude Code notes them.

use pacer_domain::{ErrorKind, ModelId, ProviderError, SessionId, WindowId, WriterId};

use super::answers::{Missing, NO_MODEL};
use super::wire::{Line, Refusal, Retry};
use crate::provider;

/// The note that stands in place of an answer.
pub fn refusal(line: &Line, said: &Refusal, writer: &WriterId) -> Result<ProviderError, Missing> {
    let status = said.api_error_status.get();
    let mut error = error(line, writer, kind(said), status)?;
    let message = line.message.0.get();
    let model = line.requested_model.get();
    let model = model.or(message.and_then(|message| message.model.get()));
    error.model = model.filter(|model| *model != NO_MODEL).map(ModelId::new);

    let mut set = |name: &str, value: Option<serde_json::Value>| {
        if let Some(value) = value {
            error.extras.set(&provider(), name, value);
        }
    };
    set("error", said.error.get().map(Into::into));
    set("api_error", said.api_error.get().map(Into::into));
    if let Some(quota) = said.quota_limits.0.get() {
        set("quota_status", quota.status.get().map(Into::into));
        // In seconds, as it was said.
        set("resets_at", quota.resets_at.get().map(Into::into));
        set("overage_status", quota.overage_status.get().map(Into::into));
        let reason = quota.overage_disabled_reason.get();
        set("overage_disabled_reason", reason.map(Into::into));
        error.window = quota.rate_limit_type.get().map(WindowId::new);
    }
    Ok(error)
}

/// The note that a request failed and is about to be sent again.
pub fn retry(line: &Line, said: &Retry, writer: &WriterId) -> Result<ProviderError, Missing> {
    let failure = said.error.0.get();
    let status = failure.and_then(|failure| failure.status.get());
    let mut error = error(line, writer, kind_of_status(status), status)?;
    if let Some(request) = failure.and_then(|failure| failure.request_id.get()) {
        error.request = Some(request.to_owned());
    }
    if let Some(attempt) = said.retry_attempt.get() {
        error
            .extras
            .set(&provider(), "retry_attempt", attempt.into());
    }
    Ok(error)
}

fn error(
    line: &Line,
    writer: &WriterId,
    kind: ErrorKind,
    status: Option<u64>,
) -> Result<ProviderError, Missing> {
    Ok(ProviderError {
        provider: provider(),
        writer: writer.clone(),
        source: None,
        at: line.at().ok_or(Missing("timestamp"))?,
        kind,
        status: status.and_then(|status| u16::try_from(status).ok()),
        session: line.session().map(SessionId::new),
        request: line.request_id.owned(),
        model: None,
        window: None,
        extras: Default::default(),
    })
}

fn kind(said: &Refusal) -> ErrorKind {
    let status = said.api_error_status.get();
    match said.error.get() {
        Some("rate_limit") => match said.api_error.get() {
            // The model needs credits that the account has not bought. No limit
            // was used up, and waiting for a reset would not help.
            Some("model_requires_usage_credits") => ErrorKind::Failed,
            Some("usage_limit_reached") => ErrorKind::LimitReached,
            _ if said.quota_limits.0.get().is_some() => ErrorKind::LimitReached,
            // Older notes say it only in words: Claude Code's own when a limit is
            // used up, the API's when requests came too fast.
            _ if repeats_the_api(said) => ErrorKind::TooFast,
            _ => ErrorKind::LimitReached,
        },
        Some("authentication_failed") => ErrorKind::Login,
        Some("overloaded") => ErrorKind::Overloaded,
        _ => kind_of_status(status),
    }
}

pub(crate) fn kind_of_status(status: Option<u64>) -> ErrorKind {
    match status {
        Some(401) => ErrorKind::Login,
        Some(429) => ErrorKind::TooFast,
        Some(529) => ErrorKind::Overloaded,
        _ => ErrorKind::Failed,
    }
}

fn repeats_the_api(said: &Refusal) -> bool {
    let content = said.message.0.get().and_then(|m| m.content.0.get());
    let mut notices = content.into_iter().flatten().filter_map(|n| n.0.get());
    notices.any(|notice| {
        notice
            .text
            .get()
            .is_some_and(|text| text.starts_with("API Error"))
    })
}

#[cfg(test)]
mod tests;
