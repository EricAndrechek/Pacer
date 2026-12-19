//! What an answer says was used.
//!
//! What Pacer counts has a field here. Every other number is kept by its name, because
//! a new one may be a new kind of token: billed, and unknown to this version. A counted
//! field that holds something else than a count leaves that kind of token unknown, and
//! what `usage` held is kept beside the request. So a later Pacer can still make
//! something of either, even when the transcript is gone.

use std::fmt;

use pacer_domain::Tokens;
use serde::de::{Deserialize, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};

use super::loose::{Count, List, Object, Text};

#[derive(Debug, Default, serde::Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
pub struct Usage<'a> {
    pub input_tokens: Count,
    pub output_tokens: Count,
    pub cache_read_input_tokens: Count,
    /// Both kinds of cache write together.
    pub cache_creation_input_tokens: Count,
    pub cache_creation: Object<CacheWrites>,
    pub output_tokens_details: Object<OutputDetails>,
    pub speed: Text<'a>,
    pub inference_geo: Text<'a>,
    pub service_tier: Text<'a>,
    pub server_tool_use: Object<ServerTools>,
    /// One for each model call behind the answer.
    pub iterations: List<Call<'a>>,
    #[serde(flatten)]
    pub others: Others,
}

/// Cache writes by how long they last, which are priced differently.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
pub struct CacheWrites {
    pub ephemeral_5m_input_tokens: Count,
    pub ephemeral_1h_input_tokens: Count,
    #[serde(flatten)]
    pub others: Others,
}

#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
pub struct OutputDetails {
    pub thinking_tokens: Count,
    #[serde(flatten)]
    pub others: Others,
}

#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
pub struct ServerTools {
    pub web_search_requests: Count,
    pub web_fetch_requests: Count,
    #[serde(flatten)]
    pub others: Others,
}

/// One model call of an answer that took several, such as a first attempt on
/// another model.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
pub struct Call<'a> {
    #[serde(rename = "type")]
    pub kind: Text<'a>,
    pub model: Text<'a>,
    pub input_tokens: Count,
    pub output_tokens: Count,
    pub cache_read_input_tokens: Count,
    pub cache_creation_input_tokens: Count,
    pub cache_creation: Object<CacheWrites>,
    #[serde(flatten)]
    pub others: Others,
}

impl Usage<'_> {
    /// Answers copied into a forked session have zeros here, so that nobody adds
    /// them up again. The model call below still says what was used, which matters
    /// once the transcript they were copied from is gone. An older copy that does
    /// not name its original is left at zero: with the true numbers nothing would
    /// tell the two apart, and the fork could be taken for the maker.
    pub fn is_blanked(&self) -> bool {
        let counts = [
            self.input_tokens,
            self.output_tokens,
            self.cache_read_input_tokens,
            self.cache_creation_input_tokens,
        ];
        counts.iter().all(|count| *count == Count::Given(0))
    }

    pub fn calls(&self) -> impl Iterator<Item = &Call<'_>> {
        let calls = self.iterations.0.get().into_iter().flatten();
        calls.filter_map(|call| call.0.get())
    }

    /// With the names of the fields that are there and hold no count.
    pub fn tokens(&self, odd: &mut Vec<&'static str>) -> Tokens {
        let tokens = tokens(
            self.input_tokens,
            self.output_tokens,
            self.cache_read_input_tokens,
            self.cache_creation_input_tokens,
            &self.cache_creation,
            odd,
        );
        let details = self.output_tokens_details.0.get();
        let thinking = details.map_or(Count::NotGiven, |details| details.thinking_tokens);
        for (is_odd, name) in [
            (self.iterations.0.is_odd(), "usage.iterations"),
            (
                self.output_tokens_details.0.is_odd(),
                "usage.output_tokens_details",
            ),
            (
                thinking == Count::Odd,
                "usage.output_tokens_details.thinking_tokens",
            ),
        ] {
            if is_odd {
                odd.push(name);
            }
        }
        tokens
    }

    /// Every number that has no field here, a few of them when there are many.
    pub fn others(&self) -> impl Iterator<Item = Other<'_>> {
        let details = self.output_tokens_details.0.get().map(|all| &all.others);
        let tools = self.server_tool_use.0.get().map(|tools| &tools.others);
        let own = [
            (None, "", Some(&self.others)),
            (None, "cache_creation.", writes(&self.cache_creation)),
            (None, "output_tokens_details.", details),
            (None, "server_tool_use.", tools),
        ];
        let calls = self.calls().enumerate().flat_map(|(index, call)| {
            [
                (Some(index), "", Some(&call.others)),
                (Some(index), "cache_creation.", writes(&call.cache_creation)),
            ]
        });
        let others = own.into_iter().chain(calls).flat_map(|(call, of, others)| {
            let others = others.into_iter().flat_map(|others| &others.0);
            others.map(move |(name, number)| Other {
                call,
                name: format!("{of}{name}"),
                number,
            })
        });
        others.take(MOST_OTHERS)
    }
}

/// A number in `usage` that Pacer does not know.
#[derive(Debug, PartialEq)]
pub struct Other<'a> {
    /// The model call it is of, when it does not stand for the whole answer.
    pub call: Option<usize>,
    pub name: String,
    pub number: &'a Number,
}

fn writes(by_kind: &Object<CacheWrites>) -> Option<&Others> {
    by_kind.0.get().map(|writes| &writes.others)
}

impl Call<'_> {
    pub fn tokens(&self, odd: &mut Vec<&'static str>) -> Tokens {
        tokens(
            self.input_tokens,
            self.output_tokens,
            self.cache_read_input_tokens,
            self.cache_creation_input_tokens,
            &self.cache_creation,
            odd,
        )
    }
}

fn tokens(
    input: Count,
    output: Count,
    cache_read: Count,
    cache_written: Count,
    by_kind: &Object<CacheWrites>,
    odd: &mut Vec<&'static str>,
) -> Tokens {
    let mut count = |count: Count, name: &'static str| {
        if count == Count::Odd {
            odd.push(name);
        }
        count.get()
    };
    let written = count(cache_written, "usage.cache_creation_input_tokens");
    let kinds = by_kind.0.get();
    let kind = |of: fn(&CacheWrites) -> Count| kinds.map_or(Count::NotGiven, of);
    let (five, hour) = (
        kind(|kinds| kinds.ephemeral_5m_input_tokens),
        kind(|kinds| kinds.ephemeral_1h_input_tokens),
    );
    let unclear = by_kind.0.is_odd() || five == Count::Odd || hour == Count::Odd;
    let five = count(five, "usage.cache_creation.ephemeral_5m_input_tokens");
    let hour = count(hour, "usage.cache_creation.ephemeral_1h_input_tokens");
    // Before Claude Code told the two kinds apart there was one, of five minutes. Where
    // it does and cannot be understood, nobody knows which kind it was.
    let split = unclear || five.unwrap_or(0) > 0 || hour.unwrap_or(0) > 0;
    let tokens = Tokens {
        input: count(input, "usage.input_tokens"),
        output: count(output, "usage.output_tokens"),
        cache_read: count(cache_read, "usage.cache_read_input_tokens"),
        cache_write_5m: if split { five } else { written.or(five) },
        cache_write_1h: hour,
        input_mixed: None,
        thinking: None,
    };
    if by_kind.0.is_odd() {
        odd.push("usage.cache_creation");
    }
    tokens
}

/// The numbers in what has no field of its own, as `outer.inner` and in a list as
/// `outer.0`. Names and numbers only: a text could be anything.
#[derive(Debug, Default, PartialEq)]
pub struct Others(Vec<(String, Number)>);

/// More new numbers than this in one place are no new kinds of tokens.
pub const MOST_OTHERS: usize = 32;

impl<'de> Deserialize<'de> for Others {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        from.deserialize_map(Numbers)
    }
}

/// The same for any value, where `Others` is only made of the rest of an object.
struct Inside(Others);

impl<'de> Deserialize<'de> for Inside {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        from.deserialize_any(Numbers).map(Self)
    }
}

struct Numbers;

impl Others {
    fn one(number: impl Into<Number>) -> Self {
        Self(vec![(String::new(), number.into())])
    }

    fn add(&mut self, name: &str, Inside(Self(inner)): Inside) {
        for (inside, number) in inner {
            if self.0.len() < MOST_OTHERS {
                let dot = if inside.is_empty() { "" } else { "." };
                self.0.push((format!("{name}{dot}{inside}"), number));
            }
        }
    }
}

impl<'de> Visitor<'de> for Numbers {
    type Value = Others;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("anything")
    }
    fn visit_u64<E>(self, number: u64) -> Result<Others, E> {
        Ok(Others::one(number))
    }
    fn visit_i64<E>(self, number: i64) -> Result<Others, E> {
        Ok(Others::one(number))
    }
    fn visit_f64<E>(self, number: f64) -> Result<Others, E> {
        Ok(Number::from_f64(number).map_or_else(Others::default, Others::one))
    }
    fn visit_unit<E>(self) -> Result<Others, E> {
        Ok(Others::default())
    }
    fn visit_bool<E>(self, _: bool) -> Result<Others, E> {
        Ok(Others::default())
    }
    fn visit_str<E>(self, _: &str) -> Result<Others, E> {
        Ok(Others::default())
    }
    fn visit_map<A: MapAccess<'de>>(self, mut object: A) -> Result<Others, A::Error> {
        let mut others = Others::default();
        while let Some((name, inner)) = object.next_entry::<Text, Inside>()? {
            others.add(name.get().unwrap_or_default(), inner);
        }
        Ok(others)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut list: A) -> Result<Others, A::Error> {
        let mut others = Others::default();
        let mut index = 0;
        while index < MOST_OTHERS {
            let Some(inner) = list.next_element()? else {
                return Ok(others);
            };
            others.add(&index.to_string(), inner);
            index += 1;
        }
        while list.next_element::<IgnoredAny>()?.is_some() {}
        Ok(others)
    }
}

/// A name as it may be stored and shown. Claude Code chooses them, but one made of
/// anything but a few plain words could hold somebody's data.
pub fn plain(name: &str) -> Option<&str> {
    let letters = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.');
    let fits = !name.is_empty() && name.len() <= 80 && name.chars().all(letters);
    fits.then_some(name)
}

/// What `usage` of this line holds, for when it cannot be understood: at most this many
/// values, four deep, and of texts only those a name could be.
pub fn as_it_was(line: &[u8]) -> Option<Value> {
    #[derive(Default, serde::Deserialize)]
    #[serde(default)]
    struct Line {
        message: Object<Message>,
    }
    #[derive(Default, serde::Deserialize)]
    #[serde(default)]
    struct Message {
        usage: Value,
    }
    let line: Line = serde_json::from_slice(line).ok()?;
    bounded(&line.message.0.get()?.usage, 4, &mut 64)
}

fn bounded(value: &Value, deep: usize, left: &mut usize) -> Option<Value> {
    *left = left.checked_sub(1)?;
    match value {
        Value::Null | Value::Bool(_) | Value::Number(_) => Some(value.clone()),
        Value::String(text) => plain(text).map(Into::into),
        Value::Array(list) if deep > 0 => {
            let list = list.iter().map_while(|one| {
                // What is left out of a list leaves its place in it.
                (*left > 0).then(|| bounded(one, deep - 1, left).unwrap_or_default())
            });
            Some(list.collect())
        }
        Value::Object(object) if deep > 0 => {
            let fields = object.iter().filter_map(|(name, value)| {
                let name = plain(name)?;
                Some((name.to_owned(), bounded(value, deep - 1, left)?))
            });
            Some(fields.collect::<Map<_, _>>().into())
        }
        Value::Array(_) | Value::Object(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_without_a_field_are_kept_by_their_place() {
        let usage: Usage = serde_json::from_str(
            r#"{"input_tokens":1,"audio_input_tokens":777,"speed":"fast","note":"secret","later":null,
                "cache_creation":{"ephemeral_1d_input_tokens":9,"ephemeral_1h_input_tokens":2},
                "new":{"a":{"b":-1},"list":[{"c":2.5},"secret",3]},"server_tool_use":{"runs":4},
                "iterations":[{"input_tokens":1},5,{"audio_input_tokens":7,"cache_creation":{"x":8}}]}"#,
        )
        .unwrap();
        let others = usage
            .others()
            .map(|other| format!("{:?} {} {}", other.call, other.name, other.number));
        let mut others: Vec<_> = others.collect();
        others.sort();
        assert_eq!(
            others,
            [
                "None audio_input_tokens 777",
                "None cache_creation.ephemeral_1d_input_tokens 9",
                "None new.a.b -1",
                "None new.list.0.c 2.5",
                "None new.list.2 3",
                "None server_tool_use.runs 4",
                "Some(1) audio_input_tokens 7",
                "Some(1) cache_creation.x 8",
            ]
        );
        assert_eq!(usage.input_tokens, Count::Given(1));
        assert_eq!(usage.speed.get(), Some("fast"));
    }

    #[test]
    fn they_are_bounded() {
        let many: String = (0..1000).map(|n| format!(r#""n{n}":[1,{n}],"#)).collect();
        let many = format!("{{{many}\"input_tokens\":1}}");
        let usage: Usage = serde_json::from_str(&many).unwrap();
        assert_eq!(usage.others().count(), MOST_OTHERS);
        assert_eq!(usage.input_tokens, Count::Given(1));
        assert_eq!(
            (plain("a_b-c.d1"), plain("a b"), plain("")),
            (Some("a_b-c.d1"), None, None)
        );
        assert_eq!(plain(&"a".repeat(81)), None);
    }

    #[test]
    fn what_usage_held_is_kept_without_what_could_be_somebodys() {
        let line = r#"{"message":{"usage":{"output_tokens":"123","input_tokens":{"text":5,"words":"not this","a":{"b":{"c":{"d":{}}}}},"geo":"us","also not this":1,"list":[1,"nor this",2]}}}"#;
        let kept = as_it_was(line.as_bytes()).unwrap();
        assert_eq!(
            kept.to_string(),
            r#"{"geo":"us","input_tokens":{"a":{"b":{}},"text":5},"list":[1,null,2],"output_tokens":"123"}"#
        );
        let list: Vec<_> = (0..10_000).collect();
        let line = format!(r#"{{"message":{{"usage":{list:?}}}}}"#);
        let kept = as_it_was(line.as_bytes()).unwrap();
        assert!(kept.as_array().unwrap().len() < 100);
        assert_eq!(as_it_was(br#"{"message":5}"#), None);
    }
}
