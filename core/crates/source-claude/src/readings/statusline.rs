//! What Claude Code tells a statusline, as the step passes it on: the share used of
//! the windows of five hours and seven days, with no word of whose they are.

use std::borrow::Cow;
use std::collections::BTreeMap;

use pacer_domain::{CLOCK_SLACK_MS, LimitReading, SessionId, UtcMs, WriterId};
use serde::Deserialize;

use super::windows::Window;
use super::{Origin, Seen, Told, Unused, first, seconds, share};
use crate::transcript::loose::{Amount, Count, Object, Text};

#[derive(Debug, Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
struct Input<'a> {
    session_id: Text<'a>,
    model: Object<Model<'a>>,
    cost: Object<Cost>,
    prompt_cache: Object<PromptCache<'a>>,
    rate_limits: Object<BTreeMap<Cow<'a, str>, Object<Level>>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
struct Model<'a> {
    id: Text<'a>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Cost {
    total_api_duration_ms: Count,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
struct PromptCache<'a> {
    ttl: Text<'a>,
    expires_at: Count,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Level {
    used_percentage: Amount,
    resets_at: Count,
}

/// How long each session had waited for answers when it was last drawn. The same again
/// is the same answer.
#[derive(Default)]
pub struct Redraws(BTreeMap<SessionId, u64>);

/// More than anyone has open. The oldest do not matter: a session met again counts as
/// met first.
const MOST_SESSIONS: usize = 1_000;

pub fn read(
    input: &[u8],
    received: UtcMs,
    writer: &WriterId,
    redraws: &mut Redraws,
) -> Result<Told, Unused> {
    let input: Input = first(input)?;
    let session = input.session_id.get().map(SessionId::new);
    // Before its first answer a session has none, and that is no fault.
    let Some(levels) = input.rate_limits.0.get() else {
        return Ok((None, vec![]));
    };
    let Some((at, undated)) = answered(&input, session.as_ref(), received, redraws) else {
        return Ok((None, vec![]));
    };
    let seen = Seen {
        writer,
        from: Origin::Statusline,
        at,
    };
    let model = input.model.0.get().and_then(|model| model.id.get());
    let mut readings = Vec::new();
    for (name, level) in levels {
        let Some(level) = level.0.get() else {
            continue;
        };
        let Some(used) = level.used_percentage.0.and_then(share) else {
            continue;
        };
        readings.push(LimitReading {
            undated,
            session: session.clone(),
            resets: level.resets_at.get().and_then(seconds),
            ..seen.reading(Window::from_words(name, model), Some(used / 100.0))
        });
    }
    Ok((None, readings))
}

/// When the answer came that the limits are from, and whether that is no more than a guess.
/// Nothing when they were read before.
///
/// Claude Code draws a session again long after its last answer: when the window changes
/// size, or every few seconds if the person set `refreshInterval`. Taken as new, the old
/// level of an idle session would pass for the account's now. So:
///
/// - a session that waited for answers no longer than before had none since;
/// - one that did had one just now;
/// - of one not met before, the prompt cache says when it was last used, because it
///   lives from then for a set time. Subagents do not move it, so the limits may be
///   newer than that, and are never older;
/// - of one that has no prompt cache either, it may have come at any time before now. So it
///   may when that was used later than now: by a clock that was wrong.
fn answered(
    input: &Input,
    session: Option<&SessionId>,
    received: UtcMs,
    redraws: &mut Redraws,
) -> Option<(UtcMs, bool)> {
    let cost = input.cost.0.get();
    let waited = cost.and_then(|cost| cost.total_api_duration_ms.get());
    if let (Some(session), Some(waited)) = (session, waited) {
        if redraws.0.len() >= MOST_SESSIONS {
            redraws.0.clear();
        }
        match redraws.0.insert(session.clone(), waited) {
            Some(before) if before == waited => return None,
            Some(_) => return Some((received, false)),
            None => {}
        }
    }
    let used = input.prompt_cache.0.get().and_then(|cache| {
        let lives = match cache.ttl.get()? {
            "5m" => 5 * 60,
            "1h" => 60 * 60,
            _ => return None,
        };
        seconds(cache.expires_at.get()?.checked_sub(lives)?)
    });
    let used = used.filter(|used| used.0 <= received.0.saturating_add(CLOCK_SLACK_MS));
    Some((
        used.map_or(received, |used| used.min(received)),
        used.is_none(),
    ))
}
