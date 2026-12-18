//! A transcript's lines as Claude Code writes them, the parts Pacer reads.
//!
//! Borrowed from the line: most of a line is prompts, answers and tool output,
//! which are passed over and never copied. They have no field here, so nothing
//! past this file can store them.

use serde::Deserialize;

use super::loose::{Amount, Count, Flag, List, Names, Object, Text};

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

#[derive(Debug, Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
pub struct Usage<'a> {
    pub input_tokens: Count,
    pub output_tokens: Count,
    pub cache_read_input_tokens: Count,
    /// Both kinds of cache write together.
    pub cache_creation_input_tokens: Count,
    pub cache_creation: Object<CacheWrites>,
    pub output_tokens_details: Object<OutputDetails>,
    pub speed: Text<'a>,
    pub inference_geo: Text<'a>,
    pub service_tier: Text<'a>,
    pub server_tool_use: Object<ServerTools>,
    /// One for each model call behind the answer.
    pub iterations: List<Call<'a>>,
}

/// Cache writes by how long they last, which are priced differently.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct CacheWrites {
    pub ephemeral_5m_input_tokens: Count,
    pub ephemeral_1h_input_tokens: Count,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct OutputDetails {
    pub thinking_tokens: Count,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct ServerTools {
    pub web_search_requests: Count,
    pub web_fetch_requests: Count,
}

/// One model call of an answer that took several, such as a first attempt on
/// another model.
#[derive(Debug, Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
pub struct Call<'a> {
    #[serde(rename = "type")]
    pub kind: Text<'a>,
    pub model: Text<'a>,
    pub input_tokens: Count,
    pub output_tokens: Count,
    pub cache_read_input_tokens: Count,
    pub cache_creation_input_tokens: Count,
    pub cache_creation: Object<CacheWrites>,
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

/// The names of the fields of one line's usage.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct UsageNames {
    pub message: Object<MessageNames>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct MessageNames {
    pub usage: Names,
}

/// Every field of a usage whose meaning is known, whether or not Pacer has a use
/// for it. Another one may be a new kind of token: billed, and not counted.
/// `fallback_credit` has only ever been null, so what it counts is still unknown.
pub const KNOWN_USAGE: &[&str] = &[
    "cache_creation",
    "cache_creation.ephemeral_1h_input_tokens",
    "cache_creation.ephemeral_5m_input_tokens",
    "cache_creation_input_tokens",
    "cache_read_input_tokens",
    "inference_geo",
    "input_tokens",
    "iterations",
    "iterations.cache_creation",
    "iterations.cache_creation.ephemeral_1h_input_tokens",
    "iterations.cache_creation.ephemeral_5m_input_tokens",
    "iterations.cache_creation_input_tokens",
    "iterations.cache_read_input_tokens",
    "iterations.input_tokens",
    "iterations.model",
    "iterations.output_tokens",
    "iterations.type",
    "output_tokens",
    "output_tokens_details",
    "output_tokens_details.thinking_tokens",
    "server_tool_use",
    "server_tool_use.web_fetch_requests",
    "server_tool_use.web_search_requests",
    "service_tier",
    "speed",
];
