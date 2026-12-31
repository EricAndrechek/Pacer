//! `/v1/tokens`: the tokens of Claude logins that the daemon asks for limits with. A token
//! itself is never in an answer: each is named by its fingerprint, a piece of its hash.

use serde::Serialize;

use crate::Moment;

/// Where they are listed (GET) and one is added (POST); `/v1/tokens/<fingerprint>` takes
/// one away (DELETE). Adding and taking away are for the socket pacer.sock alone.
pub const TOKENS: &str = "/v1/tokens";

/// `GET /v1/tokens`
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tokens {
    pub schema_version: u32,
    /// When the daemon last looked at them: every five seconds while limits are asked for.
    pub generated_at: Moment,
    /// Whether one can be added now: limits are asked for, and this daemon has the code
    /// that asks.
    pub can_add: bool,
    /// Those of one account together, in the order they are asked with.
    pub tokens: Vec<HeldToken>,
}

/// One token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HeldToken {
    /// Twelve hex digits of its SHA-256, as `limits-asked.json` names it.
    pub fingerprint: String,
    /// The public id of the account that it answered for, when it did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    /// Where it is, or was found: `claude-code` (a file), `keychain` (Claude Code's item in
    /// a Mac's keychain), `claude-swap`, `desktop` (Claude Desktop), `added` (by somebody).
    pub source: &'static str,
    /// Pacer keeps a copy of it, so that it is asked with while it works, wherever else it
    /// is gone from.
    pub is_kept: bool,
    /// Whether it can be taken away here. Claude Code's own is gone when Claude Code has it no
    /// more, and claude-swap's when claude-swap has it no more.
    pub is_removable: bool,
    /// When it ends, where that is known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ends_at: Option<Moment>,
    /// What came of the last question with it: `answered`, `refused`, `too-often`,
    /// `signed-out`, `no-network` or `not-understood`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_answer: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_asked_at: Option<Moment>,
    /// When it is asked with next, if nothing changes. None when it is not asked with
    /// again: it is for requests only, it ended, or it was not accepted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_ask_at: Option<Moment>,
    /// When an account switcher (claude-swap) last got an answer with this same token. Pacer
    /// leaves a token that it answers for to it, so that this can be later than `lastAskedAt`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub switcher_answered_at: Option<Moment>,
}

/// `POST /v1/tokens`, when the token answered for an account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenAdded {
    pub schema_version: u32,
    /// False when it was asked with and answered, and the daemon keeps it from its next look
    /// at the tokens, within seconds: the status is 202 then.
    pub is_kept: bool,
    pub token: HeldToken,
}

/// `DELETE /v1/tokens/<fingerprint>`
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenRemoved {
    pub schema_version: u32,
    /// The whole fingerprint of the one taken away.
    pub fingerprint: String,
    /// As for [`TokenAdded`].
    pub is_done: bool,
}
