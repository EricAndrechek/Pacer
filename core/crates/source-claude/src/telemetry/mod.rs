//! What Claude Code says of each request by OpenTelemetry, if it is told to
//! ([`crate::settings::Sends`]).
//!
//! It adds to the transcripts and replaces nothing. Claude Code's own small requests, such
//! as the one for a session's title, are in no transcript, and neither is anything of a
//! session that keeps none. How long an answer took is nowhere else either. Of what both
//! have, the transcript's copy counts (`pacer_domain::settle`).
//!
//! **What a person wrote stays outside.** The same messages can hold prompts, answers,
//! commands and the names of files, if somebody turned that on for a collector of their
//! own. `wire` takes texts by their names, of two kinds of events, and lets go of the rest
//! while it reads. `docs/research/claude-code-data-sources.md` has what was measured.

mod events;
mod wire;

use pacer_domain::{SourceId, UtcMs, WriterId};
use pacer_ports::{PushSource, SourceError, Told};

/// The version of this reader, which every request it makes carries. A message is read
/// once and is gone, so another version corrects nothing that is stored.
const READER: u32 = 1;

pub struct Telemetry {
    writer: WriterId,
}

impl Telemetry {
    /// `writer` is the store's id, which every fact from this machine carries.
    pub fn new(writer: WriterId) -> Self {
        Self { writer }
    }
}

fn source() -> SourceId {
    SourceId::new("telemetry")
}

impl PushSource for Telemetry {
    fn id(&self) -> SourceId {
        source()
    }

    /// `message` is one export of logs in JSON, as OTLP has it. What another program sent is
    /// no error and no fact.
    fn decode(&self, message: &[u8], received: UtcMs) -> Result<Told, SourceError> {
        let export = wire::read(message).map_err(|_| SourceError::Failed {
            what: "reading telemetry",
            code: None,
        })?;
        let mut told = Told::default();
        for (version, event) in export.events() {
            let around = events::Around {
                writer: &self.writer,
                version,
                received,
            };
            told.facts.extend(events::fact(event, &around));
            told.missed.extend(events::missed(event, &around));
        }
        // Of many requests with the same new number one is enough, with how many they were.
        told.missed.sort();
        told.missed.dedup_by(|next, kept| {
            let is_same = (&next.gap.at, &next.gap.why, &next.gap.client)
                == (&kept.gap.at, &kept.gap.why, &kept.gap.client);
            kept.gap.lines += if is_same { next.gap.lines } else { 0 };
            is_same
        });
        Ok(told)
    }
}

#[cfg(test)]
mod tests;
