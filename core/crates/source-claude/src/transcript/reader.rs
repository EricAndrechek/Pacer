//! A transcript's lines to facts, one at a time and in order.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use memchr::memmem::Finder;
use pacer_domain::{Extras, Fact, SessionEvent, SessionEventKind, SessionId, UtcMs, WriterId};
use pacer_ports::{Pass, Why};
use serde::de::IgnoredAny;

use super::answers::{self, Around, Missing};
use super::checkpoint::{GivenBy, Name, SoFar};
use super::files::Part;
use super::wire::{Line, Refusal, Retry};
use super::{ClientVersion, cost_state, refusals};
use crate::provider;

/// Most of a transcript is prompts, tool output and Claude Code's own notes. These
/// words tell the other lines apart without parsing: a quotation mark inside a
/// JSON text has a backslash before it, so nothing anyone wrote or a tool printed
/// can look like one of them.
struct Words {
    answer: Finder<'static>,
    prompt: Finder<'static>,
    title: Finder<'static>,
    agent_name: Finder<'static>,
    api_error: Finder<'static>,
    cost_state: Finder<'static>,
    used: Finder<'static>,
}

static WORDS: LazyLock<Words> = LazyLock::new(|| Words {
    answer: Finder::new(r#""assistant""#),
    prompt: Finder::new(r#""promptId""#),
    title: Finder::new(r#"-title""#),
    agent_name: Finder::new(r#""agent-name""#),
    api_error: Finder::new(r#""api_error""#),
    cost_state: Finder::new(r#""cost-state""#),
    used: Finder::new(r#""output_tokens""#),
});

/// Names, retries and totals are short lines, so a long one need not be searched for them.
const SHORT: usize = 16 * 1024;

/// What an answer used stands near the end of its line, behind all that it says.
const END: usize = 2 * 1024;

/// A line from longer after the last change of its file has a wrong date.
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

pub struct Reader<'a> {
    writer: &'a WriterId,
    part: &'a Part,
    /// When the file was last changed.
    written: UtcMs,
    pub so_far: SoFar,
    pub facts: Vec<Fact>,
    drift: BTreeSet<String>,
    names_checked: bool,
}

impl<'a> Reader<'a> {
    pub fn new(writer: &'a WriterId, part: &'a Part, written: UtcMs, so_far: SoFar) -> Self {
        Self {
            writer,
            part,
            written,
            so_far,
            facts: Vec::new(),
            drift: BTreeSet::new(),
            names_checked: false,
        }
    }

    /// What to say about this look at it. What is missing for good is in the gaps.
    pub fn pass(self) -> Pass {
        Pass {
            drift: self.drift,
            ..Pass::default()
        }
    }

    /// There is one more line that became no request, or not all of one.
    pub fn gap(&mut self, line: Option<&Line>, why: Why) {
        let can_be = |at: &UtcMs| (0..=self.written.0.saturating_add(DAY_MS)).contains(&at.0);
        let said = line.and_then(Line::at).filter(can_be);
        let at = said.or(self.so_far.at.filter(can_be));
        // As the numbers it begins with, so that nothing else can come in by it.
        let client = line.and_then(|line| line.version.get()?.parse::<ClientVersion>().ok());
        let client = client.map(|client| client.to_string());
        let gaps = &mut self.so_far.gaps;
        gaps.add(at.unwrap_or(self.written).slot(), why, client);
    }

    pub fn line(&mut self, raw: &[u8]) {
        let raw = raw
            .strip_prefix(b"\xef\xbb\xbf")
            .unwrap_or(raw)
            .trim_ascii();
        if raw.is_empty() {
            return;
        }
        let is_object = raw.starts_with(b"{") && raw.ends_with(b"}");
        if is_object && !self.matters(raw) {
            return;
        }
        match serde_json::from_slice(raw) {
            Ok(line) if is_object => self.read(&line, raw),
            _ => self.not_read(raw),
        }
    }

    /// One that is no JSON was cut off, or is two in one. One that is, and that cannot be
    /// made a line of all the same, is of a new kind, and matters when it says what was used.
    fn not_read(&mut self, raw: &[u8]) {
        let is_sound =
            std::str::from_utf8(raw).is_ok() && serde_json::from_slice::<IgnoredAny>(raw).is_ok();
        if !is_sound {
            self.gap(None, Why::Broken);
        } else if WORDS.answer.find(raw).is_some() || tells_use(raw) {
            self.gap(None, Why::Unknown);
        }
    }

    /// Whether a line can hold anything that is looked for.
    fn matters(&self, raw: &[u8]) -> bool {
        let has = |word: &Finder| word.find(raw).is_some();
        self.so_far.at.is_none()
            || has(&WORDS.answer)
            || self.changes_turn(raw)
            || tells_use(raw)
            || raw.len() < SHORT
                && (has(&WORDS.title)
                    || has(&WORDS.agent_name)
                    || has(&WORDS.api_error)
                    || has(&WORDS.cost_state))
    }

    /// Every result of a tool repeats the prompt it belongs to, so most say only
    /// what is known already.
    fn changes_turn(&self, raw: &[u8]) -> bool {
        let Some(at) = WORDS.prompt.find(raw) else {
            return false;
        };
        let after = &raw[at + WORDS.prompt.needle().len()..];
        let same = self.so_far.turn.as_deref().is_some_and(|turn| {
            let value = after.strip_prefix(b":\"");
            let rest = value.and_then(|value| value.strip_prefix(turn.as_bytes()));
            rest.is_some_and(|rest| rest.starts_with(b"\""))
        });
        !same
    }

    fn read(&mut self, line: &Line, raw: &[u8]) {
        self.first(line);
        match line.kind.get() {
            Some("assistant") => self.answer(line, raw),
            Some("system") if line.subtype.get() == Some("api_error") => {
                if let Ok(said) = serde_json::from_slice::<Retry>(raw) {
                    let error = refusals::retry(line, &said, self.writer);
                    self.keep(error.map(|error| vec![error]));
                }
            }
            Some("cost-state") => match cost_state::totals(raw, self.so_far.at, self.writer) {
                Ok(totals) => self.keep(Ok(totals)),
                // No request is missing for it, so nobody need be told.
                Err(Missing(name)) => {
                    self.drift.insert(format!("missing cost-state {name}"));
                }
            },
            Some("custom-title") => self.named(line, GivenBy::Person, line.custom_title.get()),
            Some("agent-name") => self.named(line, GivenBy::Agent, line.agent_name.get()),
            Some("ai-title") => self.named(line, GivenBy::Model, line.ai_title.get()),
            _ => {
                if let Some(prompt) = line.prompt_id.get() {
                    self.so_far.turn = Some(prompt.to_owned());
                }
                // An answer by another name. A line that tells of one in a line of its own,
                // such as how far a subagent is, has none of this in its first level.
                let message = line.message.0.get();
                if line.usage.0.get().is_some()
                    || message.is_some_and(|message| message.usage.0.get().is_some())
                    || line.request_id.is_given() && tells_use(raw)
                {
                    self.gap(Some(line), Why::Unknown);
                }
            }
        }
        self.so_far.at = self
            .so_far
            .at
            .map(|at| line.at().map_or(at, |now| at.max(now)));
    }

    /// The session began with its first line that says when, where and in which
    /// session it was written. Notes before it may say less. A fork begins with a
    /// copy, so its beginning is that of the session it came from.
    fn first(&mut self, line: &Line) {
        if self.so_far.at.is_some() {
            return;
        }
        let (Some(at), Some(session), Some(folder)) =
            (line.at(), line.session_id.get(), line.cwd.owned())
        else {
            return;
        };
        self.so_far.at = Some(at);
        if *self.part != Part::Session {
            return;
        }
        let mut extras = Extras::default();
        if let Some(entrypoint) = line.entrypoint.get() {
            extras.set(&provider(), "entrypoint", entrypoint.into());
        }
        self.event(SessionEvent {
            folder: Some(folder),
            extras,
            ..self.about(session, SessionEventKind::Started, at)
        });
        // It had its name before it was known when.
        if let Some(name) = &self.so_far.name {
            let name = name.name.clone();
            self.name_event(session, Some(name));
        }
    }

    fn answer(&mut self, line: &Line, raw: &[u8]) {
        if line.is_api_error_message.is_set()
            && let Ok(said) = serde_json::from_slice::<Refusal>(raw)
        {
            let error = refusals::refusal(line, &said, self.writer);
            self.keep(error.map(|error| vec![error]));
        }
        let around = Around {
            writer: self.writer,
            part: self.part,
            turn: self.so_far.turn.as_deref(),
        };
        let answer = match answers::answer(line, raw, &around) {
            Ok(answer) => answer,
            Err(missing) => {
                self.gap(Some(line), Why::Unknown);
                self.miss(&missing);
                return;
            }
        };
        for why in answer.gaps {
            self.gap(Some(line), why);
        }
        let finished = answer.requests.iter().any(|request| request.finished);
        if !self.keep_sound(answer.requests) {
            self.gap(Some(line), Why::Unknown);
        }
        // One line of each transcript at each read shows a new field soon enough.
        if finished && !self.names_checked {
            self.names_checked = true;
            self.check_names(line);
        }
    }

    /// A name is written again every few lines, the one Claude Code made up even
    /// after a person has chosen another. Only a better or a changed one is news.
    fn named(&mut self, line: &Line, given_by: GivenBy, name: Option<&str>) {
        let (Part::Session, Some(session)) = (self.part, line.session_id.get()) else {
            return;
        };
        let known = self.so_far.name.as_ref();
        match name {
            Some(name) => {
                if known.is_some_and(|known| {
                    known.given_by > given_by || known.given_by == given_by && known.name == name
                }) {
                    return;
                }
                let name = name.to_owned();
                // The same words from someone better are no new name.
                let news = known.is_none_or(|known| known.name != name);
                self.so_far.name = Some(Name {
                    given_by,
                    name: name.clone(),
                });
                if news {
                    self.name_event(session, Some(name));
                }
            }
            None => {
                if known.is_some_and(|known| known.given_by == given_by) {
                    self.so_far.name = None;
                    self.name_event(session, None);
                }
            }
        }
    }

    /// Lines with a name do not say when they were written. The line before them
    /// does, and each name is later than the one before it.
    fn name_event(&mut self, session: &str, name: Option<String>) {
        let Some(now) = self.so_far.at else {
            return;
        };
        let after = self.so_far.named_at.map(|UtcMs(last)| UtcMs(last + 1));
        let at = after.map_or(now, |after| now.max(after));
        self.so_far.named_at = Some(at);
        self.event(SessionEvent {
            name,
            ..self.about(session, SessionEventKind::Named, at)
        });
    }

    fn about(&self, session: &str, event: SessionEventKind, at: UtcMs) -> SessionEvent {
        SessionEvent {
            provider: provider(),
            writer: self.writer.clone(),
            other_writers: vec![],
            at,
            session: SessionId::new(session),
            event,
            name: None,
            folder: None,
            extras: Extras::default(),
        }
    }

    fn event(&mut self, event: SessionEvent) {
        self.keep(Ok(vec![event]));
    }

    fn keep<F: Into<Fact>>(&mut self, facts: Result<Vec<F>, Missing>) {
        match facts {
            Ok(facts) => drop(self.keep_sound(facts)),
            Err(missing) => self.miss(&missing),
        }
    }

    /// A store refuses a whole batch for one fact that cannot be, such as one from
    /// before 1970, so one goes no further than here. Says whether all of them could be.
    fn keep_sound<F: Into<Fact>>(&mut self, facts: Vec<F>) -> bool {
        let all = facts.len();
        let before = self.facts.len();
        let facts = facts.into_iter().map(Into::into);
        self.facts
            .extend(facts.filter(|fact| Fact::check(fact).is_ok()));
        self.facts.len() - before == all
    }

    fn miss(&mut self, Missing(name): &Missing) {
        self.drift.insert(format!("missing {name}"));
    }

    fn check_names(&mut self, line: &Line) {
        let message = line.message.0.get();
        let usage = message.and_then(|message| message.usage.0.get());
        let expected = [
            ("sessionId", line.session_id.is_given()),
            ("requestId", line.request_id.is_given()),
            ("cwd", line.cwd.is_given()),
            ("version", line.version.is_given()),
            ("message.id", message.is_some_and(|m| m.id.is_given())),
            ("message.model", message.is_some_and(|m| m.model.is_given())),
            (
                "usage.input_tokens",
                usage.is_some_and(|usage| usage.input_tokens.get().is_some()),
            ),
            (
                "usage.output_tokens",
                usage.is_some_and(|usage| usage.output_tokens.get().is_some()),
            ),
        ];
        let missing = expected.iter().filter(|(_, there)| !there);
        let missing = missing.map(|(name, _)| format!("missing {name}"));
        self.drift.extend(missing);
    }
}

fn tells_use(raw: &[u8]) -> bool {
    let end = &raw[raw.len().saturating_sub(END)..];
    WORDS.used.find(end).is_some()
}

#[cfg(test)]
mod tests;
