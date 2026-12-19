//! An export of logs as OTLP has it in JSON, the parts Pacer reads.
//!
//! Borrowed from the message: what is not taken is never copied, and is gone with the
//! message. [`TEXTS`] is the only way for a text to get past this file.

use serde::{Deserialize, Deserializer};
use serde_json::Number;

use crate::transcript::loose::{Amount, Object, Text, Whole, pick};

/// What Claude Code calls its own events. Any program can send logs here.
const SCOPE: &str = "com.anthropic.claude_code.events";

/// The events that are read. All others are about what somebody did and wrote.
const EVENTS: [&str; 2] = [REQUEST, ERROR];
pub const REQUEST: &str = "api_request";
pub const ERROR: &str = "api_error";

/// The attributes whose text is kept, all of them names that Claude Code or the provider
/// chooses. Not `error`, which can repeat what was sent, and not `agent.name` and its like,
/// which people choose.
const TEXTS: [&str; 13] = [
    "agent_id",
    "cache_outcome",
    "cache_ttl",
    "effort",
    "event.name",
    "model",
    "prompt.id",
    "query_source",
    "request_id",
    "request_status",
    "service.version",
    "session.id",
    "speed",
];

/// The longest of those seen has 40 letters. A model's name at a cloud can have 150.
const LONGEST_TEXT: usize = 200;

/// Twice what Claude Code puts into one message, and into one event.
const MOST_IN_A_LIST: usize = 1024;
const MOST_ATTRIBUTES: usize = 64;

pub fn read(message: &[u8]) -> serde_json::Result<Export<'_>> {
    serde_json::from_slice(message)
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default, bound(deserialize = "'de: 'a"))]
pub struct Export<'a> {
    resource_logs: Useful<ResourceLogs<'a>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default, bound(deserialize = "'de: 'a"))]
struct ResourceLogs<'a> {
    resource: Object<Resource<'a>>,
    scope_logs: Useful<ScopeLogs<'a>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
struct Resource<'a> {
    attributes: Attributes<'a>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default, bound(deserialize = "'de: 'a"))]
struct ScopeLogs<'a> {
    scope: Object<Scope<'a>>,
    log_records: Useful<Event<'a>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
struct Scope<'a> {
    name: Text<'a>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default, bound(deserialize = "'de: 'a"))]
pub struct Event<'a> {
    /// Nanoseconds since 1970: a text, as a JSON number would lose some of them.
    pub time_unix_nano: Text<'a>,
    pub attributes: Attributes<'a>,
}

impl Export<'_> {
    /// Each event, with the version of the Claude Code that sent it.
    pub fn events(&self) -> impl Iterator<Item = (Option<&str>, &Event<'_>)> {
        self.resource_logs.0.iter().flat_map(|logs| {
            let resource = logs.resource.0.get();
            let version = resource.and_then(|of| of.attributes.text("service.version"));
            let events = logs.scope_logs.0.iter().flat_map(|of| &of.log_records.0);
            events.map(move |event| (version, event))
        })
    }
}

/// A list without what is of no use in it: a message can be long, and nearly all of it is
/// about something else.
#[derive(Debug)]
struct Useful<T>(Vec<T>);

trait MaybeUseful {
    fn is_useful(&self) -> bool;
}

impl MaybeUseful for ResourceLogs<'_> {
    fn is_useful(&self) -> bool {
        !self.scope_logs.0.is_empty()
    }
}

impl MaybeUseful for ScopeLogs<'_> {
    fn is_useful(&self) -> bool {
        let scope = self.scope.0.get();
        let is_ours = scope.is_some_and(|scope| scope.name.get() == Some(SCOPE));
        is_ours && !self.log_records.0.is_empty()
    }
}

impl MaybeUseful for Event<'_> {
    fn is_useful(&self) -> bool {
        let name = self.attributes.text("event.name");
        name.is_some_and(|name| EVENTS.contains(&name))
    }
}

impl<T> Default for Useful<T> {
    fn default() -> Self {
        Self(vec![])
    }
}

impl<'de, T: Deserialize<'de> + MaybeUseful> Deserialize<'de> for Useful<T> {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let useful = |one: Object<T>| one.0.given().filter(T::is_useful);
        pick(from, MOST_IN_A_LIST, useful).map(Self)
    }
}

/// What an event says, by name: numbers, and the [`TEXTS`].
#[derive(Debug, Default)]
pub struct Attributes<'a>(Vec<(Text<'a>, Value<'a>)>);

#[derive(Debug)]
enum Value<'a> {
    Text(Text<'a>),
    Number(Number),
}

impl<'de: 'a, 'a> Deserialize<'de> for Attributes<'a> {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let known = |one: Object<Attribute<'a>>| {
            let Attribute { key, value } = one.0.given()?;
            let value = value.0.given()?;
            let whole = value.int_value.0.map(Number::from);
            let number = || value.double_value.0.and_then(Number::from_f64);
            if let Some(number) = whole.or_else(number) {
                return Some((key, Value::Number(number)));
            }
            let is_kept = key.get().is_some_and(|key| TEXTS.contains(&key));
            is_kept.then_some((key, Value::Text(value.string_value)))
        };
        pick(from, MOST_ATTRIBUTES, known).map(Self)
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
struct Attribute<'a> {
    key: Text<'a>,
    value: Object<AnyValue<'a>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default, bound(deserialize = "'de: 'a"))]
struct AnyValue<'a> {
    string_value: Text<'a>,
    int_value: Whole,
    double_value: Amount,
}

impl Attributes<'_> {
    /// The text of this name, if it is a word, as all of [`TEXTS`] are: without a space, and
    /// not long.
    pub fn text(&self, name: &str) -> Option<&str> {
        let text = self.0.iter().find_map(|(key, value)| match value {
            Value::Text(text) if key.get() == Some(name) => text.get(),
            _ => None,
        })?;
        let is_word =
            text.len() <= LONGEST_TEXT && text.bytes().all(|byte| byte.is_ascii_graphic());
        is_word.then_some(text)
    }

    pub fn number(&self, name: &str) -> Option<&Number> {
        let mut numbers = self.numbers();
        numbers.find_map(|(key, number)| (key == name).then_some(number))
    }

    pub fn numbers(&self) -> impl Iterator<Item = (&str, &Number)> {
        self.0.iter().filter_map(|(key, value)| match value {
            Value::Number(number) => Some((key.get()?, number)),
            Value::Text(_) => None,
        })
    }
}
