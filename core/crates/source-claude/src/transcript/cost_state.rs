//! Claude Code's own account of a session: what it has cost so far, by model.
//!
//! It is the only trace of requests that no transcript has, such as those for a title
//! or a summary. It also has all the others in it, so it is kept and never counted:
//! what is in it twice cannot be told apart from what is in it alone.

use std::borrow::Cow;
use std::collections::BTreeMap;

use pacer_domain::{
    Extras, ModelId, ReportedCost, SessionId, Tokens, Unit, UsageTotal, UtcMs, WriterId,
};
use serde::Deserialize;

use super::answers::Missing;
use super::loose::{Amount, Count, Object, Text};
use super::{READER, source};
use crate::provider;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default, bound(deserialize = "'de: 'a"))]
struct CostState<'a> {
    session_id: Text<'a>,
    /// When Claude Code was started, in milliseconds since 1970. Starting it again with
    /// the same session begins again at nothing.
    start_time: Count,
    model_usage: Object<BTreeMap<Cow<'a, str>, Object<ModelUsage>>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ModelUsage {
    input_tokens: Count,
    output_tokens: Count,
    thinking_tokens: Count,
    cache_read_input_tokens: Count,
    cache_creation_input_tokens: Count,
    #[serde(rename = "cacheCreationEphemeral5mInputTokens")]
    cache_creation_5m: Count,
    #[serde(rename = "cacheCreationEphemeral1hInputTokens")]
    cache_creation_1h: Count,
    web_search_requests: Count,
    #[serde(rename = "costUSD")]
    cost_usd: Amount,
}

/// One for each model. The line does not say when it was written: `at` is the time of
/// the line before it. Each is larger than the last, which it replaces.
pub fn totals(
    raw: &[u8],
    at: Option<UtcMs>,
    writer: &WriterId,
) -> Result<Vec<UsageTotal>, Missing> {
    let state: CostState = serde_json::from_slice(raw).map_err(|_| Missing("cost-state"))?;
    let session = state.session_id.get().ok_or(Missing("sessionId"))?;
    let start = state.start_time.get().and_then(|at| at.try_into().ok());
    let start = UtcMs(start.ok_or(Missing("startTime"))?);
    let models = state.model_usage.0.get().into_iter().flatten();
    let totals = models.filter_map(|(model, used)| {
        let used = used.0.get()?;
        Some(UsageTotal {
            provider: provider(),
            writer: writer.clone(),
            other_writers: vec![],
            source: source(),
            reader: READER,
            at: at.unwrap_or(start).max(start),
            session: Some(SessionId::new(session)),
            turn: None,
            from: Some(start),
            to: None,
            account: None,
            model: Some(ModelId::new(&**model)),
            requests: None,
            tokens: used.tokens(),
            cost: used.cost_usd.0.map(|amount| ReportedCost {
                amount,
                unit: Unit::new("usd"),
                extras: Extras::default(),
            }),
            counted: false,
            extras: used.extras(),
        })
    });
    Ok(totals.collect())
}

impl ModelUsage {
    fn tokens(&self) -> Tokens {
        Tokens {
            input: self.input_tokens.get(),
            output: self.output_tokens.get(),
            cache_read: self.cache_read_input_tokens.get(),
            cache_write_5m: self.cache_creation_5m.get(),
            cache_write_1h: self.cache_creation_1h.get(),
            input_mixed: None,
            thinking: self.thinking_tokens.get(),
        }
    }

    fn extras(&self) -> Extras {
        let mut extras = Extras::default();
        let mut set = |name: &str, count: Count| {
            if let Some(count) = count.get().filter(|count| *count > 0) {
                extras.set(&provider(), name, count.into());
            }
        };
        set("web_search_requests", self.web_search_requests);
        // Both kinds together, when it does not say how much of it was which.
        if self.cache_creation_5m.get().is_none() && self.cache_creation_1h.get().is_none() {
            set(
                "cache_creation_input_tokens",
                self.cache_creation_input_tokens,
            );
        }
        extras
    }
}

#[cfg(test)]
mod tests {
    use pacer_domain::Fact;
    use serde_json::json;

    use super::super::files::Part;
    use super::super::testing::read;
    use super::*;

    const PROMPT: &str = r#"{"type":"user","timestamp":"2026-11-04T12:00:00.000Z","sessionId":"s1","cwd":"/work/acme","promptId":"p1"}"#;

    fn state(start: u64, output: u64) -> String {
        format!(
            r#"{{"type":"cost-state","sessionId":"s1","totalCostUSD":0.5,"startTime":{start},"modelUsage":{{"model-a":{{"inputTokens":7,"outputTokens":{output},"thinkingTokens":2,"cacheReadInputTokens":30,"cacheCreationInputTokens":9,"webSearchRequests":1,"costUSD":0.25}},"model-b":{{"inputTokens":1,"outputTokens":1,"cacheReadInputTokens":0,"cacheCreationInputTokens":9,"cacheCreationEphemeral5mInputTokens":4,"cacheCreationEphemeral1hInputTokens":5,"webSearchRequests":0,"costUSD":"?"}}}},"hasUnknownModelCost":false}}"#
        )
    }

    #[test]
    fn what_a_session_says_it_cost_is_kept_and_not_counted() {
        let start = 1_793_793_000_000;
        let (facts, pass) = read(&Part::Session, &[PROMPT, &state(start, 50)]);
        let totals: Vec<_> = facts
            .iter()
            .filter_map(|fact| match fact {
                Fact::Total(total) => Some(total),
                _ => None,
            })
            .collect();
        let [a, b] = totals[..] else {
            panic!("{facts:?}")
        };
        assert_eq!(
            serde_json::to_value(a).unwrap(),
            json!({
                "provider": "claude-code", "writer": "w1", "source": "transcript",
                "reader": READER, "at": 1_793_793_600_000_i64, "session": "s1",
                "from": start, "model": "model-a", "in": 7, "out": 50, "cache_read": 30,
                "thinking": 2, "cost": {"amount": 0.25, "unit": "usd"}, "counted": false,
                "claude-code.web_search_requests": 1,
                "claude-code.cache_creation_input_tokens": 9,
            })
        );
        assert_eq!(
            (b.tokens.cache_write_5m, b.tokens.cache_write_1h),
            (Some(4), Some(5))
        );
        assert_eq!((&b.cost, b.extras.is_empty()), (&None, true));
        assert!(pass.is_nothing());

        // One without a start cannot be told from the ones before it.
        let odd = state(start, 1).replace("startTime", "began");
        let (facts, pass) = read(&Part::Session, &[PROMPT, &odd]);
        assert_eq!(facts.len(), 1); // the session's beginning
        assert!(pass.is_nothing());
        assert_eq!(
            pass.drift,
            ["missing cost-state startTime".to_owned()].into()
        );
    }
}
