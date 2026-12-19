//! What the plugin sends where Claude Code keeps the answers from it
//! (`core/plugins/claude-readings`): what every plugin may ask for, which is what a
//! statusline has. So no word of whose the limits are, and none of a model's own.
//!
//! The plugin sends this only when it hears no answers. If it did before, the login is
//! another one now: from this reading on nobody knows the session's account.

use pacer_domain::{LimitReading, SessionId, UtcMs, WriterId};
use serde::Deserialize;

use super::plugin::FORM;
use super::windows::Window;
use super::{Origin, Seen, Told, Unused, first, share};
use crate::transcript::loose::{Amount, Count, List, Text};
use crate::transcript::time;

#[derive(Debug, Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
struct Message<'a> {
    v: Count,
    at: Count,
    session: Text<'a>,
    usage: List<Level<'a>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase", bound(deserialize = "'de: 'a"))]
struct Level<'a> {
    kind: Text<'a>,
    percent_used: Amount,
    resets_at: Text<'a>,
}

pub fn read(message: &[u8], received: UtcMs, writer: &WriterId) -> Result<Told, Unused> {
    let message: Message = first(message)?;
    let levels = match (message.v.get(), message.usage.0.get()) {
        (Some(FORM), Some(levels)) => levels,
        (Some(form), _) if form > FORM => return Err(Unused::Newer),
        _ => return Err(Unused::Unreadable),
    };
    let taken = message.at.get().and_then(|at| i64::try_from(at).ok());
    let seen = Seen {
        writer,
        from: Origin::Usage,
        at: taken.map_or(received, |at| UtcMs(at).min(received)),
    };
    let session = message.session.get().map(SessionId::new);
    let readings = levels.iter().filter_map(|level| {
        let level = level.0.get()?;
        let used = level.percent_used.0.and_then(share)?;
        Some(LimitReading {
            session: session.clone(),
            unheard: true,
            resets: level.resets_at.get().and_then(time::parse),
            ..seen.reading(
                Window::from_words(level.kind.get()?, None),
                Some(used / 100.0),
            )
        })
    });
    Ok((None, readings.collect()))
}
