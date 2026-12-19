//! One record as one line of JSON: what is exported, backed up and, later,
//! synced. The format is specified in `core/docs/record-format.md`.

use std::borrow::Cow;
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{Fact, FactKey, Invalid, SettingChange};

/// Raised only when an older reader would misunderstand a line. A new field or a
/// new kind of record does not raise it: older readers keep both untouched.
pub const FORMAT_VERSION: u32 = 1;

/// The fields around every record. No fact may use these names.
pub(crate) const ENVELOPE: [&str; 3] = ["v", "t", "key"];

#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::large_enum_variant)] // nearly every record is a fact
pub enum Record {
    Fact(Fact),
    Setting(SettingChange),
    /// A kind this version does not know. Never applied to a store, and written
    /// back exactly as it was read.
    Unknown(Map<String, Value>),
}

/// Why a line was not read. Never quotes the line: it can hold anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordError {
    /// Written in a later format. Nothing in it can be trusted to mean what it
    /// seems to.
    Newer(u32),
    /// Not JSON, or a field missing or of the wrong type, at this column.
    Malformed {
        column: usize,
    },
    Invalid(Invalid),
    /// The line's key is not the key of what it says.
    WrongKey,
}

impl fmt::Display for RecordError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Newer(version) => write!(
                f,
                "record format {version}, this Pacer reads {FORMAT_VERSION}"
            ),
            Self::Malformed { column } => write!(f, "malformed record at column {column}"),
            Self::Invalid(invalid) => invalid.fmt(f),
            Self::WrongKey => f.write_str("the record's key does not match its fields"),
        }
    }
}

impl std::error::Error for RecordError {}

impl From<serde_json::Error> for RecordError {
    fn from(error: serde_json::Error) -> Self {
        // Not the error's own text, which quotes the value it did not expect.
        Self::Malformed {
            column: error.column(),
        }
    }
}

impl From<Invalid> for RecordError {
    fn from(invalid: Invalid) -> Self {
        Self::Invalid(invalid)
    }
}

#[derive(Serialize)]
struct Line<'a, T> {
    v: u32,
    t: &'a str,
    key: FactKey,
    #[serde(flatten)]
    body: &'a T,
}

#[derive(Deserialize)]
pub(crate) struct Head<'a> {
    pub v: u32,
    #[serde(borrow)]
    pub t: Cow<'a, str>,
    #[serde(borrow, default)]
    pub key: Option<Cow<'a, str>>,
}

/// The record as one line, without the line break.
pub fn write_record(record: &Record) -> String {
    let line = match record {
        Record::Fact(fact) => serde_json::to_string(&Line {
            v: FORMAT_VERSION,
            t: fact.kind(),
            key: fact.key(),
            body: fact,
        }),
        Record::Setting(change) => serde_json::to_string(&Line {
            v: FORMAT_VERSION,
            t: "setting",
            key: change.slot(),
            body: change,
        }),
        Record::Unknown(fields) => serde_json::to_string(fields),
    };
    // Maps with text keys and finite numbers always become JSON.
    line.unwrap_or_default()
}

pub fn read_record(line: &str) -> Result<Record, RecordError> {
    let head: Head = serde_json::from_str(line)?;
    if head.v > FORMAT_VERSION {
        return Err(RecordError::Newer(head.v));
    }
    let (record, key) = if head.t == "setting" {
        let mut change: SettingChange = serde_json::from_str(line)?;
        for envelope in ENVELOPE {
            change.extras.remove(envelope);
        }
        change.check()?;
        let key = change.slot();
        (Record::Setting(change), key)
    } else if let Some(fact) = Fact::from_json(&head.t, line) {
        let fact = fact?;
        fact.check()?;
        let key = fact.key();
        (Record::Fact(fact), key)
    } else {
        return Ok(Record::Unknown(serde_json::from_str(line)?));
    };
    // The key is redundant on purpose: a service that only drops repeats can use
    // it without knowing the fields, and a line changed on the way shows.
    match head.key {
        Some(stated) if stated != key.as_str() => Err(RecordError::WrongKey),
        _ => Ok(record),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limit::tests::reading;
    use crate::{ProviderId, WindowKind};

    const REQUEST: &str = r#"{"v":1,"t":"request","key":"request/claude-code/transcript/req_1/msg_1","provider":"claude-code","writer":"w1","source":"transcript","reader":2,"at":1766000000000,"request":"req_1","message":"msg_1","session":"s1","model":"model-a","folder":"/w/acme","client":"2.1.352","done":true,"in":3,"out":289,"cache_read":1200,"cache_5m":0,"cache_1h":40,"cost":{"amount":0.000042,"unit":"usd"},"claude-code.ttft_ms":812,"from_the_future":{"a":[1,2.5,null]}}"#;

    #[test]
    fn a_line_comes_back_byte_for_byte() {
        let record = read_record(REQUEST).unwrap();
        assert_eq!(write_record(&record), REQUEST);
        let Record::Fact(Fact::Request(request)) = record else {
            panic!("a request")
        };
        assert_eq!(request.tokens.output, Some(289));
        assert_eq!(request.tokens.thinking, None);
        assert_eq!(
            request
                .extras
                .get(&ProviderId::new("claude-code"), "ttft_ms"),
            Some(&Value::from(812))
        );
    }

    #[test]
    fn the_specification_shows_real_records() {
        let specification = include_str!("../../../docs/record-format.md");
        // The batch's own first and last line have no key.
        let record = |line: &&str| line.starts_with('{') && line.contains("\"key\":");
        let examples: Vec<_> = specification.lines().filter(record).collect();
        assert_eq!(examples.len(), 13);
        for line in examples {
            let record = read_record(line).unwrap_or_else(|error| panic!("{error}: {line}"));
            if !matches!(record, Record::Unknown(_)) {
                assert_eq!(write_record(&record), line);
            }
        }
    }

    #[test]
    fn a_reading_comes_back_with_its_precision_and_unknown_words() {
        let mut reading = reading(1_766_000_000_000, 46.0);
        reading.kind = WindowKind::from(String::from("lunar"));
        let record = Record::Fact(reading.into());
        let line = write_record(&record);
        assert!(line.contains(r#""fraction":0.46,"step":0.01"#), "{line}");
        assert!(line.contains(r#""window_kind":"lunar""#), "{line}");
        assert_eq!(read_record(&line).unwrap(), record);
    }

    #[test]
    fn what_a_newer_pacer_adds_anywhere_comes_back() {
        for line in [
            r#"{"v":1,"t":"folder","key":"folder/w1/%2Fw%2Facme/5","provider":"claude-code","writer":"w1","at":5,"folder":"/w/acme","state":"repository","repo":{"main":"/w/acme","top":"/w/acme","remotes":[{"name":"origin","address":"git.example/acme/app","fetched":7}],"shallow":true}}"#,
            r#"{"v":1,"t":"total","key":"total/claude-code/agent/writer/w1/s1////","provider":"claude-code","writer":"w1","source":"agent","reader":1,"at":5,"session":"s1","cost":{"amount":2.0,"unit":"usd","of_plan":0.5}}"#,
            r#"{"v":1,"t":"setting","key":"setting/alerts/project/git.example%2Facme","name":"alerts","scope":"project","scope_of":"git.example/acme","value":true,"at":5,"writer":"w1"}"#,
        ] {
            let record = read_record(line).unwrap_or_else(|error| panic!("{error}: {line}"));
            assert!(!matches!(record, Record::Unknown(_)));
            assert_eq!(write_record(&record), line);
        }
    }

    #[test]
    fn a_kind_from_a_newer_pacer_is_kept_whole() {
        let line = r#"{"at":5,"key":"mood/1","t":"mood","v":1,"writer":"w1"}"#;
        let record = read_record(line).unwrap();
        assert!(matches!(record, Record::Unknown(_)));
        assert_eq!(write_record(&record), line);
    }

    #[test]
    fn a_bad_line_says_why_and_never_quotes_itself() {
        let error = |line: &str| read_record(line).unwrap_err();
        assert_eq!(
            error(&REQUEST.replace(r#""v":1"#, r#""v":2"#)),
            RecordError::Newer(2)
        );
        assert!(matches!(
            error(&REQUEST[..200]),
            RecordError::Malformed { .. }
        ));
        assert_eq!(
            error(&REQUEST.replace("req_1\",\"message", "req_2\",\"message")),
            RecordError::WrongKey
        );
        assert!(matches!(
            error(&REQUEST.replace("1766000000000", "-5")),
            RecordError::Invalid(_)
        ));
        let secret = error(&REQUEST.replace("\"out\":289", "\"out\":\"hunter2\""));
        assert!(!format!("{secret} {secret:?}").contains("hunter2"));
    }
}
