//! A transcript's lines as Claude Code writes them, the parts Pacer reads.
//!
//! Borrowed from the line: most of a line is prompts, answers and tool output,
//! which are passed over and never copied. They have no field here, so nothing
//! past this file can store them.

use serde::Deserialize;
use serde::de::IgnoredAny;

use super::loose::{Amount, Count, Flag, List, Object, Text};
use super::usage::Usage;

/// Any line. Lines of every kind share their outer fields.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default, bound(deserialize = "'de: 'a"))]
pub struct Line<'a> {
    #[serde(rename = "type")]
    pub kind: Text<'a>,
    pub subtype: Text<'a>,
    pub uuid: Text<'a>,
    pub timestamp: Text<'a>,
    pub session_id: Text<'a>,
    /// On a line that a forked session copied: the session that made the request.
    pub request_session_id: Text<'a>,
    /// The same, as an earlier version wrote it.
    pub forked_from: Object<ForkedFrom<'a>>,
    pub cwd: Text<'a>,
    pub version: Text<'a>,
    pub request_id: Text<'a>,
    #[serde(rename = "costUSD")]
    pub cost_usd: Amount,
    pub is_api_error_message: Flag,
    pub message: Object<Message<'a>>,
    /// Never seen here: an answer has it in its message. Looked at to notice a new kind of
    /// line that says what was used.
    pub usage: Object<IgnoredAny>,

    /// On a person's line and on tool results: the prompt they belong to.
    pub prompt_id: Text<'a>,

    pub custom_title: Text<'a>,
    pub agent_name: Text<'a>,
    pub ai_title: Text<'a>,

    pub entrypoint: Text<'a>,
    pub session_kind: Text<'a>,
    pub git_branch: Text<'a>,
    pub is_sidechain: Flag,
    pub agent_id: Text<'a>,
    pub requested_model: Text<'a>,
    pub advisor_model: Text<'a>,
    pub effort: Text<'a>,
    pub per_turn_effort: Text<'a>,
    pub prompt_cache_requested: Text<'a>,
    pub attribution_agent: Text<'a>,
    pub attribution_skill: Text<'a>,
    pub attribution_plugin: Text<'a>,
    pub attribution_mcp_server: Text<'a>,
    pub attribution_mcp_tool: Text<'a>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default, bound(deserialize = "'de: 'a"))]
pub struct ForkedFrom<'a> {
    pub session_id: Text<'a>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
pub struct Message<'a> {
    pub id: Text<'a>,
    pub model: Text<'a>,
    /// Null in every copy of a streamed message but the finished one.
    pub stop_reason: Text<'a>,
    pub usage: Object<Usage<'a>>,
    pub diagnostics: Object<Diagnostics<'a>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
pub struct Diagnostics<'a> {
    pub cache_miss_reason: Object<CacheMiss<'a>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
pub struct CacheMiss<'a> {
    #[serde(rename = "type")]
    pub kind: Text<'a>,
}

/// What an assistant line says when, in place of an answer, it reports an error.
/// Read on its own because such lines are rare.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default, bound(deserialize = "'de: 'a"))]
pub struct Refusal<'a> {
    pub error: Text<'a>,
    pub api_error: Text<'a>,
    pub api_error_status: Count,
    pub quota_limits: Object<Quota<'a>>,
    pub message: Object<Notice<'a>>,
}

/// The limit that refused a request.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default, bound(deserialize = "'de: 'a"))]
pub struct Quota<'a> {
    pub status: Text<'a>,
    pub rate_limit_type: Text<'a>,
    /// Seconds since 1970.
    pub resets_at: Count,
    pub overage_status: Text<'a>,
    pub overage_disabled_reason: Text<'a>,
}

/// Claude Code's own words for an error. Looked at to tell one kind from another
/// on lines older than the fields above, and never kept.
#[derive(Debug, Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
pub struct Notice<'a> {
    pub content: List<NoticeText<'a>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
pub struct NoticeText<'a> {
    pub text: Text<'a>,
}

/// A `system` line about a request that failed and was tried again.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default, bound(deserialize = "'de: 'a"))]
pub struct Retry<'a> {
    pub error: Object<RetryError<'a>>,
    pub retry_attempt: Count,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default, bound(deserialize = "'de: 'a"))]
pub struct RetryError<'a> {
    pub status: Count,
    pub request_id: Text<'a>,
}
