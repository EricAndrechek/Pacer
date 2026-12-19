//! An event as a fact.

use pacer_domain::{
    Extras, Fact, ModelId, ProviderError, Request, RequestId, SessionId, Tokens, TurnId, UtcMs,
    WriterId,
};
use pacer_ports::Pass;

use super::wire::{ERROR, Event, REQUEST};
use super::{READER, source};
use crate::provider;
use crate::transcript::{kind_of_status, plain};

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
pub fn fact(event: &Event, around: &Around, pass: &mut Pass) -> Option<Fact> {
    match event.attributes.text("event.name")? {
        REQUEST => request(event, around, pass).map(Fact::from),
        ERROR => Some(error(event, around).into()),
        _ => None,
    }
}

/// Without the provider's id it is nothing: nobody could tell that the transcript has the
/// same request. Claude Code up to 2.1.100 gave none.
fn request(event: &Event, around: &Around, pass: &mut Pass) -> Option<Request> {
    let says = &event.attributes;
    let id = RequestId::new(says.text("request_id")?, None);
    let tokens = tokens(event);
    for (name, number) in says.numbers() {
        if name.ends_with("_tokens") && !KNOWN.contains(&name) && number.as_f64() != Some(0.0) {
            pass.uncounted.extend(plain(name).map(str::to_owned));
        }
    }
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
