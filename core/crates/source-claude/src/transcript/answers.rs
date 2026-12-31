//! An assistant's line as requests.

use std::collections::BTreeSet;

use pacer_domain::{
    Extras, ModelId, ReportedCost, Request, RequestId, SessionId, Tokens, TurnId, Unit, UtcMs,
    WriterId,
};
use pacer_ports::{Mark, Why};
use serde_json::Value;

use super::files::Part;
use super::lines::fingerprint;
use super::loose::Text;
use super::usage::{self, Call, Usage, plain};
use super::wire::{Line, Message};
use super::{READER, source};
use crate::provider;

/// The model named on lines that Claude Code wrote itself, such as an error shown
/// in place of an answer. Nothing was sent and nothing was used.
pub const NO_MODEL: &str = "<synthetic>";

/// A field that no fact can be made without.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Missing(pub &'static str);

/// What is known of a line from before it and around it.
pub struct Around<'a> {
    pub writer: &'a WriterId,
    pub part: &'a Part,
    pub turn: Option<&'a str>,
}

#[derive(Debug, Default)]
pub struct Answer {
    /// One, or one for each model call when the answer took several. None for a line
    /// Claude Code made up.
    pub requests: Vec<Request>,
    /// What the line says and no request does. Either all of it, or the names of numbers
    /// Pacer has no field for and of fields that hold something else than they did.
    pub gaps: Vec<Why>,
}

pub fn answer(line: &Line, raw: &[u8], around: &Around) -> Result<Answer, Missing> {
    let message = line.message.0.get().ok_or(Missing("message"))?;
    let model = message.model.get();
    if model == Some(NO_MODEL) {
        return Ok(Answer::default());
    }
    let at = line.at().ok_or(Missing("timestamp"))?;
    let has_id = line.request_id.get().or(message.id.get()).is_some();
    let nothing = Usage::default();
    let (usage, mut odd) = match message.usage.0.get() {
        Some(usage) => (usage, vec![]),
        // An id and a model are enough to know that there was a request. What it used is
        // then unknown, which is not the same as nothing.
        None if has_id && model.is_some() => (&nothing, vec!["usage"]),
        None => return Err(Missing("message.usage")),
    };

    let id = identify(line, message, raw, None);
    let answer = Request {
        provider: provider(),
        writer: around.writer.clone(),
        other_writers: vec![],
        source: source(),
        reader: READER,
        at,
        id: id.clone(),
        session: line.session().map(SessionId::new),
        other_sessions: line.copied_into().map(SessionId::new).into_iter().collect(),
        turn: around.turn.map(TurnId::new),
        model: model.map(ModelId::new),
        folder: line.cwd.owned(),
        other_folders: vec![],
        login: None,
        client: line.version.owned(),
        finished: message.stop_reason.is_given(),
        tokens: usage.tokens(&mut odd),
        speed: usage.speed.owned(),
        region: usage.inference_geo.owned(),
        cost: None,
        extras: extras(line, message, usage, around.part),
    };
    let mut uncounted = BTreeSet::new();
    let calls: Vec<&Call> = usage.calls().collect();
    let mut requests = if calls.len() > 1 || line.is_copy() && usage.is_blanked() {
        let part = |index| identify(line, message, raw, Some(index));
        split(&answer, &calls, part, &mut odd)
    } else {
        vec![]
    };
    // Calls that Claude Code all made up say nothing. The line's own usage does.
    if requests.is_empty() {
        requests.push(answer);
    }
    if let Some(last) = requests.iter_mut().find(|request| request.id == id) {
        for_the_whole_answer(last, line, usage);
        keep_others(last, usage, &mut uncounted);
        if !odd.is_empty()
            && let Some(usage) = usage::as_it_was(raw)
        {
            last.extras.set(&provider(), "usage", usage);
        }
    }
    // Claude Code always says both. With neither, nothing is known of what was used.
    let said = |of: fn(&Tokens) -> Option<u64>| {
        let mut requests = requests.iter();
        requests.all(|request| of(&request.tokens).is_some())
    };
    let gaps = match (said(|tokens| tokens.input), said(|tokens| tokens.output)) {
        (false, false) => vec![Why::Unknown],
        (input, output) => {
            odd.extend((!input).then_some("usage.input_tokens"));
            odd.extend((!output).then_some("usage.output_tokens"));
            uncounted.extend(odd.into_iter().map(str::to_owned));
            uncounted.into_iter().map(Why::Uncounted).collect()
        }
    };
    Ok(Answer { requests, gaps })
}

/// One request for each model call. The line's own usage is that of the last call
/// only, and has held a mixture of several, so the others' tokens would be lost
/// and would have been priced as the wrong model.
fn split(
    answer: &Request,
    calls: &[&Call],
    part: impl Fn(u32) -> RequestId,
    odd: &mut Vec<&'static str>,
) -> Vec<Request> {
    let mut requests = Vec::with_capacity(calls.len());
    for (index, call) in (0..).zip(calls) {
        let model = match call.model.get() {
            Some(NO_MODEL) => continue,
            Some(model) => Some(ModelId::new(model)),
            None => answer.model.clone(),
        };
        let mut request = Request {
            model,
            tokens: call.tokens(odd),
            ..answer.clone()
        };
        // What an only call is called is said with the line's other extras.
        if let Some(kind) = call.kind.get().filter(|_| calls.len() > 1) {
            request
                .extras
                .set(&provider(), "iteration_type", kind.into());
        }
        // The last one is the answer and keeps the line's own id.
        if index as usize + 1 < calls.len() {
            request.id = part(index);
        }
        requests.push(request);
    }
    requests
}

/// What a line says once however many calls the answer took. Only the last call
/// gets it, so that no sum over the calls holds it twice.
fn for_the_whole_answer(last: &mut Request, line: &Line, usage: &Usage) {
    let details = usage.output_tokens_details.0.get();
    last.tokens.thinking = details.and_then(|details| details.thinking_tokens.get());
    last.cost = line.cost_usd.0.map(|amount| ReportedCost {
        amount,
        unit: Unit::new("usd"),
        extras: Extras::default(),
    });
    let Some(tools) = usage.server_tool_use.0.get() else {
        return;
    };
    let counts = [
        ("web_search_requests", tools.web_search_requests),
        ("web_fetch_requests", tools.web_fetch_requests),
    ];
    for (name, count) in counts {
        if let Some(count) = count.get().filter(|count| *count > 0) {
            last.extras.set(&provider(), name, count.into());
        }
    }
}

/// Numbers Pacer does not know are kept by their place. One that is nothing is nothing
/// that was not counted.
fn keep_others(last: &mut Request, usage: &Usage, uncounted: &mut BTreeSet<String>) {
    for other in usage.others() {
        let place = match other.call {
            Some(call) => format!("usage.iterations.{call}.{}", other.name),
            None => format!("usage.{}", other.name),
        };
        let name = plain(&place).map(|_| format!("usage.{}", other.name));
        if name.is_some() {
            last.extras
                .set(&provider(), &place, other.number.clone().into());
        }
        if other.number.as_f64() != Some(0.0) {
            uncounted.insert(name.unwrap_or_else(|| "usage.(not a plain name)".to_owned()));
        }
    }
}

/// Without the provider's id for the request, that of its message does: all copies of
/// a streamed answer have it, in every transcript they are copied to. Of one that is
/// not Anthropic's nobody knows that it is used once: a gateway may begin again at 1 for
/// each session. With neither, every line counts, as nothing says which of them are
/// copies. The line's own id then names it, the same in a copy of the transcript, and a
/// line that has none is known by its content.
fn identify(line: &Line, message: &Message, raw: &[u8], part: Option<u32>) -> RequestId {
    let id = match (line.request_id.get(), message.id.get(), line.session()) {
        (Some(request), message, _) => RequestId::new(request, message.map(str::to_owned)),
        (None, Some(message), _) if message.starts_with("msg_") => RequestId::known_as(message),
        (None, Some(message), Some(session)) => RequestId::known_as(format!("{session} {message}")),
        _ => RequestId::known_as(line.uuid.owned().unwrap_or_else(|| fingerprint(raw))),
    };
    match part {
        Some(part) => id.part(part),
        None => id,
    }
}

/// What tells the requests of a session's subagents and workflows from those of its own thread:
/// any of these, as [`extras`] sets them.
pub fn helper_marks() -> [Mark; 3] {
    let kind = |kind: &str| ("file_kind", kind.into());
    [
        ("is_sidechain", true.into()),
        kind("subagent"),
        kind("workflow"),
    ]
}

/// What else the line says about the request. No ids but those of the agent and
/// the workflow run, so most requests of a session have the same.
fn extras(line: &Line, message: &Message, usage: &Usage, part: &Part) -> Extras {
    let mut extras = Extras::default();
    let mut set = |name: &str, value: Value| extras.set(&provider(), name, value);

    let cache_miss = message.diagnostics.0.get();
    let cache_miss = cache_miss.and_then(|d| d.cache_miss_reason.0.get());
    let nothing = Text::default();
    let texts = [
        ("entrypoint", &line.entrypoint),
        ("session_kind", &line.session_kind),
        ("git_branch", &line.git_branch),
        ("agent_id", &line.agent_id),
        ("requested_model", &line.requested_model),
        ("advisor_model", &line.advisor_model),
        ("effort", &line.effort),
        ("per_turn_effort", &line.per_turn_effort),
        ("prompt_cache_requested", &line.prompt_cache_requested),
        ("attribution_agent", &line.attribution_agent),
        ("attribution_skill", &line.attribution_skill),
        ("attribution_plugin", &line.attribution_plugin),
        ("attribution_mcp_server", &line.attribution_mcp_server),
        ("attribution_mcp_tool", &line.attribution_mcp_tool),
        ("stop_reason", &message.stop_reason),
        ("service_tier", &usage.service_tier),
        (
            "cache_miss_reason",
            cache_miss.map_or(&nothing, |m| &m.kind),
        ),
    ];
    for (name, text) in texts {
        if let Some(text) = text.get() {
            set(name, text.into());
        }
    }

    // What is so for nearly every request is not said a million times: where a
    // flag or a count is absent, it is false, none, or one model call.
    if line.is_sidechain.is_set() {
        set("is_sidechain", true.into());
    }
    let mut calls = usage.calls();
    match (calls.next(), calls.count()) {
        (Some(only), 0) => {
            if let Some(kind) = only.kind.get().filter(|kind| *kind != "message") {
                set("iteration_type", kind.into());
            }
        }
        (Some(_), more) => set("iterations", (more + 1).into()),
        (None, _) => {}
    }
    match part {
        Part::Session | Part::Unknown => {}
        Part::Subagent => set("file_kind", "subagent".into()),
        Part::Workflow { run } => {
            set("file_kind", "workflow".into());
            set("workflow_run", run.as_str().into());
        }
    }
    extras
}

impl Line<'_> {
    pub fn at(&self) -> Option<UtcMs> {
        self.timestamp.get().and_then(super::time::parse)
    }

    /// The session that did the work. A forked session begins with a copy of the
    /// lines it was forked from, under its own id; newer versions also say on
    /// each answer whose request it was.
    pub fn session(&self) -> Option<&str> {
        self.copied_from().or(self.session_id.get())
    }

    /// The session that has this copy, when the work was done in another.
    fn copied_into(&self) -> Option<&str> {
        let from = self.copied_from()?;
        self.session_id.get().filter(|session| *session != from)
    }

    fn is_copy(&self) -> bool {
        self.copied_from().is_some()
    }

    fn copied_from(&self) -> Option<&str> {
        let forked_from = self.forked_from.0.get();
        let made_by = self.request_session_id.get();
        made_by.or(forked_from.and_then(|from| from.session_id.get()))
    }
}

#[cfg(test)]
mod tests;
