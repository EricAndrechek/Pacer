//! What the Mac app kept until 0.10 (`HeldCredential.swift`, `TokenPoolStore.swift`): one
//! credential, or a list of them with where each came from. Of each only the token, when it
//! ends and its plan are taken. Never the token that renews a login: Pacer renews none.

use pacer_domain::UtcMs;
use serde_json::Value;

use super::{Held, Source};
use crate::logins::file::{Login, Mark, hash_of};
use crate::logins::plan::Plan;

/// Swift counts dates in seconds from 2001.
const SWIFT_EPOCH_S: f64 = 978_307_200.0;

/// Those in `text` that may still ask. Nothing of what is wrong with it is said: it has
/// tokens in it.
pub fn read(text: &str, now: UtcMs) -> Vec<Held> {
    let Ok(mut value) = serde_json::from_str::<Value>(text) else {
        return vec![];
    };
    let all: Vec<(&Value, Option<&str>)> = match &value {
        Value::Array(list) => list
            .iter()
            .filter_map(|it| Some((it.get("credential")?, it.get("source")?.as_str())))
            .collect(),
        one @ Value::Object(_) => vec![(one, None)],
        _ => vec![],
    };
    let held = all
        .into_iter()
        .filter_map(|(credential, source)| one(credential, source, now))
        .collect();
    // The tokens that renew logins are in it too.
    super::wipe(&mut value);
    held
}

fn one(credential: &Value, source: Option<&str>, now: UtcMs) -> Option<Held> {
    let token = credential.get("accessToken")?.as_str()?;
    let is_one = token.starts_with("sk-ant-oat01-")
        && token.len() <= 4096
        && token.bytes().all(|byte| byte.is_ascii_graphic());
    let until = match credential.get("expiresAt") {
        None | Some(Value::Null) => None,
        Some(at) => Some(UtcMs(((at.as_f64()? + SWIFT_EPOCH_S) * 1000.0) as i64)),
    };
    if !is_one || until.is_some_and(|until| until <= now) {
        return None;
    }
    let text = |name: &str| credential.get(name)?.as_str().map(str::to_owned);
    let source = match source {
        Some("desktop") => Source::Desktop,
        Some("parked") => Source::ClaudeSwap,
        Some("override") => Source::Added,
        Some("keychain") => Source::Keychain,
        // A copy of an earlier login ("held"), the one alone, or a word of a later app: Claude
        // Code's item in the keychain or Claude Desktop's, and nobody can say which.
        _ => Source::Imported,
    };
    Some(Held {
        login: std::sync::Arc::new(Login {
            token: pacer_ports::Secret::new(token.to_owned()),
            mark: Mark {
                id: hash_of(token),
                ends: None,
                kind: String::new(),
            },
            until,
            may_ask: true,
            plan: Plan {
                subscription: text("subscriptionType"),
                tier: text("rateLimitTier"),
            },
            since: now,
        }),
        source,
        added: now,
        install: None,
        more: super::Rest::default(),
    })
}
