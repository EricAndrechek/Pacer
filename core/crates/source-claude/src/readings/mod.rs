//! How much of the limits is used, and whose they are, as Claude Code shows it
//! while it works. Two programs watch it and tell what they saw in its own words:
//! the plugin, after each answer, and the statusline step, at each redraw. Both leave
//! files in the inbox (`core/docs/inbox.md`), and [`Inbox`] takes them in. Where an
//! organization keeps the answers from plugins, the plugin tells what Claude Code says of
//! them to everybody, and that is a source of its own.
//!
//! What every reading here has in common:
//!
//! - **It is old by one answer.** Claude Code shows what the server said with the
//!   last answer, from before that answer was counted, and can show a point less
//!   than the usage page: `low_by`.
//! - **It is as fine as it was shown**, a hundredth: `step`.
//! - **It is never from the future.** A clock that was wrong when it was taken must
//!   not make it outlive the readings after it. Nobody knows then when it was taken, and
//!   a reading says so when its whole file is dated ahead.
//!
//! Only a plugin that sees the answers hears which account they are for. All other readings
//! carry their session, and find the account by it if the plugin, or anything else, ever named it.
//!
//! **Transcripts name accounts too, and are not used for this.** `session-owner` and
//! `bridge-session` lines say who was signed in to claude.ai when the session, or its
//! remote control, began. The first is not written with a setup token, and both often name
//! another account than the one that answers, as people switch under a running session.

mod inbox;
mod left;
mod plugin;
mod repeats;
mod statusline;
mod usage;
pub(crate) mod windows;

use std::sync::Arc;

use pacer_domain::{AccountId, AccountLink, Extras, Fact, LimitReading, SourceId, UtcMs, WriterId};
use pacer_ports::Pass;

pub use inbox::Inbox;
use left::Left;
pub use left::LoginsLeft;
pub(crate) use plugin::REALM;
use repeats::Repeats;
pub use windows::{API_WINDOWS, ApiWindow};

/// The source of readings that name no account and no model's own limit, because Claude
/// Code keeps the answers from the plugin. Doctor and setup say so.
pub const PLUGIN_USAGE: &str = "plugin-usage";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    Plugin,
    Statusline,
    /// The plugin, where it does not see the answers.
    Usage,
}

impl Origin {
    fn source(self) -> SourceId {
        SourceId::new(match self {
            Self::Plugin => "plugin",
            Self::Statusline => "statusline",
            Self::Usage => PLUGIN_USAGE,
        })
    }
}

/// What came out of messages.
#[derive(Default)]
struct Said {
    facts: Vec<Fact>,
    pass: Pass,
}

/// Why nothing of a message was used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unused {
    Unreadable,
    /// It is in a form that a later version knows.
    Newer,
}

/// When a message came, as far as its file can say.
#[derive(Debug, Clone, Copy)]
struct Received {
    /// Nothing in it happened later.
    at: UtcMs,
    /// The clock was ahead when it was written. What it dates later than `at` happened
    /// before now, and nobody knows when. So whose a session is, is better known from any
    /// other message, all of which come after this.
    ahead: Option<UtcMs>,
}

/// Reads messages of every kind. There is one for all of them, as what one said need not
/// be stored again from another.
struct Decoder {
    writer: WriterId,
    seen: Repeats,
    /// `None` where nobody told how to ask.
    left: Option<Arc<Left>>,
    redraws: statusline::Redraws,
    scopes: plugin::Scopes,
}

impl Decoder {
    /// `writer` is the store's id, which every fact from this machine carries.
    fn new(writer: WriterId, left: Option<Arc<Left>>) -> Self {
        Self {
            writer,
            seen: Repeats::default(),
            left,
            redraws: statusline::Redraws::default(),
            scopes: plugin::Scopes::default(),
        }
    }

    /// Adds to `said` what the message says, or that it could not be read.
    fn read(
        &mut self,
        from: Origin,
        message: &[u8],
        received: Received,
        said: &mut Said,
    ) -> Result<(), Unused> {
        let Received {
            at: received,
            ahead,
        } = received;
        let read = match from {
            Origin::Plugin => plugin::read(
                message,
                received,
                &self.writer,
                &mut self.scopes,
                &mut said.pass,
            ),
            Origin::Statusline => {
                statusline::read(message, received, &self.writer, &mut self.redraws)
            }
            Origin::Usage => usage::read(message, received, &self.writer),
        };
        if read == Err(Unused::Unreadable) {
            said.pass.skipped += 1;
        }
        let (mut link, mut readings) = read?;
        if let Some(before) = ahead {
            let links = link.iter_mut().filter(|link| link.at == received);
            links.for_each(|link| link.at = before);
            let guessed = readings.iter_mut().filter(|it| it.at == received);
            guessed.for_each(|reading| reading.undated = true);
        }
        if let Some(link) = link {
            let is_refused = readings.iter().any(|it| it.refusing == Some(true));
            let left = self.left.as_ref();
            let left = |account: &AccountId| left?.when(account, is_refused);
            if self.seen.is_new_link(&link, is_refused, left) {
                self.keep(link.into(), said);
            }
        }
        for reading in readings {
            for reading in self.seen.take(reading) {
                self.keep(reading.into(), said);
            }
        }
        Ok(())
    }

    /// The last reading of each limit that was held back as a repeat.
    fn rest(&mut self, said: &mut Said) {
        for reading in self.seen.rest() {
            self.keep(reading.into(), said);
        }
    }

    fn keep(&self, fact: Fact, said: &mut Said) {
        match fact.check() {
            Ok(()) => said.facts.push(fact),
            Err(_) => said.pass.skipped += 1,
        }
    }
}

type Told = (Option<AccountLink>, Vec<LimitReading>);

/// The first JSON value of a message. Two writers of one file can leave the end of a
/// longer message after a shorter one.
fn first<'de, T: serde::Deserialize<'de>>(message: &'de [u8]) -> Result<T, Unused> {
    let mut values = serde_json::Deserializer::from_slice(message).into_iter::<T>();
    values.next().and_then(Result::ok).ok_or(Unused::Unreadable)
}

/// What all sources know the same way about a reading.
struct Seen<'a> {
    writer: &'a WriterId,
    from: Origin,
    at: UtcMs,
}

impl Seen<'_> {
    fn reading(&self, window: windows::Window, share: Option<f64>) -> LimitReading {
        LimitReading {
            provider: crate::provider(),
            writer: self.writer.clone(),
            other_writers: vec![],
            at: self.at,
            undated: false,
            source: self.from.source(),
            account: None,
            linked: false,
            session: None,
            unheard: false,
            login: None,
            window: window.id,
            label: window.label,
            kind: window.kind,
            length_ms: window.length_ms,
            scope: window.scope,
            scope_of: window.scope_of,
            scope_is_number: window.is_numbered,
            amount: pacer_domain::Amount {
                fraction: share,
                ..Default::default()
            },
            step: Some(0.01),
            low_by: Some(0.01),
            starts: None,
            resets: None,
            at_end: vec![],
            refusing: None,
            binding: None,
            severity: None,
            extras: Extras::default(),
        }
    }
}

/// A share of a limit. Over 1 is possible; below 0 or no number is nonsense.
fn share(number: f64) -> Option<f64> {
    (number.is_finite() && number >= 0.0).then_some(number)
}

fn seconds(since_1970: u64) -> Option<UtcMs> {
    let at = i64::try_from(since_1970).ok()?.checked_mul(1000)?;
    (at > 0).then_some(UtcMs(at))
}

#[cfg(test)]
mod tests;
