//! An event as a fact.

use std::collections::BTreeSet;

use pacer_domain::{
    Extras, Fact, ModelId, ProviderError, Request, RequestId, SessionId, Tokens, TurnId, UtcMs,
    WriterId,
};
use pacer_ports::{Gap, Missed, Why};

use super::wire::{ERROR, Event, REQUEST};
use super::{READER, source};
use crate::provider;
use crate::transcript::{NO_MODEL, kind_of_status, plain};

/// No extras: what has a field of its own, what says the same as one that has, and what is
/// nearly always the same. Each would take as much room as all the tokens of a request.
///
/// The cost is among them. Claude Code works it out from the tokens and a price list that
/// came with it. Pacer does the same with the prices of that day.
const KNOWN: [&str; 11] = [
    "context_window_size",
    "cache_creation_1h_tokens",
    "cache_creation_5m_tokens",
    "cache_creation_tokens",
    "cache_read_tokens",
    "cost_usd",
    "cost_usd_micros",
    "event.sequence",
    "input_tokens",
    "output_tokens",
    "status_code",
];

/// Of those the ones that are counted, and whether every request has them.
const COUNTED: [(&str, bool); 6] = [
    ("cache_creation_1h_tokens", false),
    ("cache_creation_5m_tokens", false),
    ("cache_creation_tokens", false),
    ("cache_read_tokens", false),
    ("input_tokens", true),
    ("output_tokens", true),
];

/// More new numbers than this say nothing about one request.
const MOST_OTHERS: usize = 16;

/// What is known of an event from around it.
pub struct Around<'a> {
    pub writer: &'a WriterId,
    /// Of the Claude Code that sent it.
    pub version: Option<&'a str>,
    pub received: UtcMs,
}

/// `None` when it lacks what a fact needs.
pub fn fact(event: &Event, around: &Around) -> Option<Fact> {
    match event.attributes.text("event.name")? {
        REQUEST if is_made(event) => request(event, around).map(Fact::from),
        ERROR => Some(error(event, around).into()),
        _ => None,
    }
}

/// Whether a model was asked: Claude Code also says things itself, as that a limit is reached.
fn is_made(event: &Event) -> bool {
    event.attributes.text("model") != Some(NO_MODEL)
}

/// What it says was used and is in no fact, in the words for lines of transcripts.
pub fn missed(event: &Event, around: &Around) -> Vec<Missed> {
    let says = &event.attributes;
    if says.text("event.name") != Some(REQUEST) || !is_made(event) {
        return vec![];
    }
    let whys = match says.text("request_id") {
        Some(_) => uncounted(event).into_iter().map(Why::Uncounted).collect(),
        None if is_in_transcripts(says.text("query_source")) => vec![],
        None => vec![Why::Unknown],
    };
    let missed = whys.into_iter().map(|why| Missed {
        provider: provider(),
        gap: Gap {
            at: at(event, around).slot(),
            why,
            client: around.version.map(str::to_owned),
            lines: 1,
        },
        gone: true,
    });
    missed.collect()
}

/// Claude Code up to 2.1.100 never says which request it speaks of. One of somebody's work
/// is in a transcript, which tells for itself what could not be read there. Claude Code's
/// own small ones are in none.
fn is_in_transcripts(query_source: Option<&str>) -> bool {
    query_source
        .is_some_and(|of| ["repl_main_thread", "sdk"].contains(&of) || of.starts_with("agent:"))
}

/// The names of the tokens that it has and nobody knows, and of those that everybody knows
/// and that are missing or no whole number.
fn uncounted(event: &Event) -> BTreeSet<String> {
    let says = &event.attributes;
    let new = says.numbers().filter(|(name, number)| {
        name.contains("tokens") && !KNOWN.contains(name) && number.as_f64() != Some(0.0)
    });
    let new = new.filter_map(|(name, _)| plain(name));
    let odd = COUNTED.iter().filter(|(name, is_always_there)| {
        let number = says.number(name);
        number.map_or(*is_always_there, |number| number.as_u64().is_none())
    });
    let odd = odd.map(|(name, _)| *name);
    new.take(MOST_OTHERS)
        .chain(odd)
        .map(str::to_owned)
        .collect()
}

/// Without the provider's id it is nothing: nobody could tell that the transcript has the
/// same request. Claude Code up to 2.1.100 gave none.
fn request(event: &Event, around: &Around) -> Option<Request> {
    let says = &event.attributes;
    let id = RequestId::new(says.text("request_id")?, None);
    let tokens = tokens(event);
    Some(Request {
        provider: provider(),
        writer: around.writer.clone(),
        other_writers: vec![],
        source: source(),
        reader: READER,
        at: at(event, around),
        id,
        session: says.text("session.id").map(SessionId::new),
        other_sessions: vec![],
        turn: says.text("prompt.id").map(TurnId::new),
        model: says.text("model").map(ModelId::new),
        // Nothing says where it was.
        folder: None,
        other_folders: vec![],
        login: None,
        client: around.version.map(str::to_owned),
        // One that was cancelled or broke off says so, and has an estimate for its output.
        finished: tokens.output.is_some() && says.text("request_status").is_none(),
        tokens,
        speed: says.text("speed").map(str::to_owned),
        region: None,
        cost: None,
        extras: extras(event),
    })
}

fn tokens(event: &Event) -> Tokens {
    let count = |name| event.attributes.number(name).and_then(|it| it.as_u64());
    let written = count("cache_creation_tokens");
    let five = count("cache_creation_5m_tokens");
    let hour = count("cache_creation_1h_tokens");
    // Both are 0 when the answer did not tell the two kinds apart. Like in a transcript it
    // is then the one there was before.
    let split = five.unwrap_or(0) > 0 || hour.unwrap_or(0) > 0;
    Tokens {
        input: count("input_tokens"),
        output: count("output_tokens"),
        cache_read: count("cache_read_tokens"),
        cache_write_5m: if split { five } else { written.or(five) },
        cache_write_1h: hour,
        input_mixed: None,
        thinking: None,
    }
}

/// The last attempt at a request that failed. What Claude Code says of it in words is not
/// read: it can be anything.
fn error(event: &Event, around: &Around) -> ProviderError {
    let says = &event.attributes;
    let status = says.number("status_code").and_then(|it| it.as_u64());
    ProviderError {
        provider: provider(),
        writer: around.writer.clone(),
        source: Some(source()),
        at: at(event, around),
        kind: kind_of_status(status),
        status: status.and_then(|status| u16::try_from(status).ok()),
        session: says.text("session.id").map(SessionId::new),
        request: says.text("request_id").map(str::to_owned),
        model: says.text("model").map(ModelId::new),
        window: None,
        extras: extras(event),
    }
}

/// When the answer ended. Facts of a wrong clock are as wrong as those of a transcript.
fn at(event: &Event, around: &Around) -> UtcMs {
    let nanos = event.time_unix_nano.get().and_then(|it| it.parse().ok());
    let nanos = nanos.filter(|nanos: &i64| *nanos > 0);
    nanos.map_or(around.received, |nanos| UtcMs(nanos / 1_000_000))
}

/// What else it says, under the names the transcript has for the same: of texts those that
/// `wire` lets through, and every number, as a new one may be what a later Pacer needs.
fn extras(event: &Event) -> Extras {
    let mut extras = Extras::default();
    let says = &event.attributes;
    for name in [
        "agent_id",
        "cache_outcome",
        "cache_ttl",
        "effort",
        "query_source",
        "request_status",
    ] {
        if let Some(text) = says.text(name) {
            extras.set(&provider(), name, text.into());
        }
    }
    let others = says.numbers().filter(|(name, _)| !KNOWN.contains(name));
    for (name, number) in others.take(MOST_OTHERS) {
        if let Some(name) = plain(name) {
            extras.set(&provider(), name, number.clone().into());
        }
    }
    extras
}
