//! Messages as Claude Code 2.1.353 sent them, with every id and text replaced.

use pacer_domain::{ErrorKind, Fact, ProviderError, Request};
use serde_json::{Value, json};

use super::*;

/// Of a session with `OTEL_LOG_USER_PROMPTS`, `_TOOL_DETAILS` and `_ASSISTANT_RESPONSES`. What
/// a person could have written is `ACME-MARKER in` and the name of the attribute.
const EVERYTHING_LOGGED: &str = include_str!("tests/everything-logged.json");
/// The first of each kind of request of an interactive session, and an interrupted one.
const BACKGROUND: &str = include_str!("tests/background.json");
const ERRORS: &str = include_str!("tests/errors.json");

const RECEIVED: UtcMs = UtcMs(1_766_000_500_000);

fn decode(message: &str) -> Result<(Vec<Fact>, Pass), SourceError> {
    Telemetry::new(WriterId::new("w1")).decode(message.as_bytes(), RECEIVED)
}

fn facts(message: &str) -> Vec<Fact> {
    let (facts, pass) = decode(message).unwrap();
    assert_eq!(pass, Pass::default());
    for fact in &facts {
        assert_eq!(fact.check(), Ok(()));
    }
    facts
}

fn requests(message: &str) -> Vec<Request> {
    let requests = facts(message).into_iter().filter_map(|fact| match fact {
        Fact::Request(request) => Some(request),
        _ => None,
    });
    requests.collect()
}

fn errors(message: &str) -> Vec<ProviderError> {
    let errors = facts(message).into_iter().filter_map(|fact| match fact {
        Fact::Error(error) => Some(error),
        _ => None,
    });
    errors.collect()
}

/// A message with one request that has these attributes besides its name.
fn message(attributes: &Value) -> String {
    let attributes = attributes.as_object().unwrap().iter();
    let attributes = attributes.map(|(key, value)| json!({ "key": key, "value": value }));
    let name = json!({ "key": "event.name", "value": { "stringValue": "api_request" } });
    let attributes: Vec<_> = std::iter::once(name).chain(attributes).collect();
    let records = json!([{ "timeUnixNano": "1766000000123456789", "attributes": attributes }]);
    let scope = json!({ "name": "com.anthropic.claude_code.events" });
    json!({ "resourceLogs": [{ "scopeLogs": [{ "scope": scope, "logRecords": records }] }] })
        .to_string()
}

#[test]
fn a_request_has_all_that_claude_code_says_of_it() {
    let requests = requests(EVERYTHING_LOGGED);
    let told = serde_json::to_value(&requests[0]).unwrap();
    assert_eq!(
        told,
        json!({
            "provider": "claude-code",
            "writer": "w1",
            "source": "telemetry",
            "reader": 1,
            "at": 1_766_000_010_786_i64,
            "request": "req_011AcmeAcmeAcmeAcme0001",
            "session": "00000000-0000-4000-8000-000000000001",
            "turn": "00000000-0000-4000-8000-000000000002",
            "model": "claude-haiku-5-5",
            "client": "2.1.353",
            "done": true,
            "in": 2,
            "out": 614,
            "cache_read": 12392,
            "cache_5m": 0,
            "cache_1h": 7113,
            "speed": "normal",
            "cost": { "amount": 0.001_853_72, "unit": "usd" },
            "claude-code.cache_outcome": "cold",
            "claude-code.cache_ttl": "1h",
            "claude-code.context_window_size": 1_000_000,
            "claude-code.duration_ms": 2611,
            "claude-code.effort": "medium",
            "claude-code.query_source": "sdk",
            "claude-code.ttft_ms": 468,
        })
    );
    // A subagent's.
    let agent = requests[1].extras.get(&crate::provider(), "agent_id");
    assert_eq!(agent, Some(&json!("a0000000000000001")));
    assert_eq!(requests.len(), 3);
}

#[test]
fn nothing_that_a_person_wrote_gets_through() {
    for message in [EVERYTHING_LOGGED, ERRORS] {
        assert!(message.matches("ACME-MARKER").count() >= 8);
        let facts = format!("{:?}", decode(message).unwrap());
        assert!(!facts.contains("ACME"), "{facts}");
    }
    // Where a name is expected, too, and with any name of an attribute.
    let long = "x".repeat(201);
    for text in ["what I typed", "line\nline", "prénom", &long] {
        let text = json!({ "stringValue": text });
        let message = message(&json!({
            "request_id": { "stringValue": "req_1" }, "model": text, "effort": text,
            "session.id": text, "prompt.id": text, "query_source": text, "error": text,
            "agent.name": { "stringValue": "reviewer" }, "new": { "stringValue": "word" },
            "list": { "arrayValue": { "values": [{ "stringValue": "word" }] } },
        }));
        let [request] = &requests(&message)[..] else {
            panic!("one request");
        };
        let fields = serde_json::to_value(request).unwrap();
        let names: Vec<_> = fields.as_object().unwrap().keys().collect();
        assert_eq!(
            names,
            [
                "at", "done", "provider", "reader", "request", "source", "writer"
            ]
        );
    }
}

#[test]
fn claude_codes_own_requests_are_like_any_other() {
    let requests = requests(BACKGROUND);
    let told: Vec<_> = requests
        .iter()
        .map(|it| {
            let of = it.extras.get(&crate::provider(), "query_source").unwrap();
            let tokens = &it.tokens;
            let numbers = [tokens.input, tokens.output, tokens.cache_read];
            (
                of.as_str().unwrap(),
                numbers.map(Option::unwrap),
                it.finished,
            )
        })
        .collect();
    assert_eq!(
        told,
        [
            ("quota_check", [8, 1, 0], true),
            ("generate_session_title", [1202, 16, 0], true),
            ("repl_main_thread", [2, 10, 19755], true),
            ("web_fetch_apply", [267, 152, 0], true),
            ("prompt_suggestion", [539, 41, 30117], true),
            ("compact", [1764, 670, 30085], true),
            // Interrupted: an estimate.
            ("repl_main_thread", [10, 33, 0], false),
        ]
    );
    assert!(requests.iter().all(|it| it.id.request().is_some()));
}

#[test]
fn an_error_has_its_status_and_not_its_words() {
    let errors = errors(ERRORS);
    let told: Vec<_> = errors
        .iter()
        .map(|it| (it.kind.clone(), it.status, it.request.is_some()))
        .collect();
    assert_eq!(
        told,
        [
            (ErrorKind::TooFast, Some(429), true),
            (ErrorKind::Overloaded, Some(529), true),
            (ErrorKind::Login, Some(401), true),
            (ErrorKind::Failed, Some(400), true),
            // Without a connection.
            (ErrorKind::Failed, None, false),
        ]
    );
    let extra = |name| errors[1].extras.get(&crate::provider(), name);
    assert_eq!(extra("attempt"), Some(&json!(2)));
    assert_eq!(extra("duration_ms"), Some(&json!(4)));
    assert_eq!(errors[1].source, Some(source()));
}

#[test]
fn what_another_program_sends_is_nothing() {
    let other = EVERYTHING_LOGGED.replace("com.anthropic.claude_code.events", "acme");
    for nothing in [
        other.as_str(),
        "{}",
        "[]",
        r#"{"resourceMetrics":[{"scopeMetrics":[]}]}"#,
        r#"{"resourceLogs":null}"#,
        r#"{"resourceLogs":{"resource":1}}"#,
        r#"{"resourceLogs":[1,[],{"scopeLogs":[{"scope":5,"logRecords":"x"}]}]}"#,
    ] {
        assert_eq!(facts(nothing), []);
    }
    for broken in ["", "{", "\u{1f}\u{8b}", &EVERYTHING_LOGGED[..9000], "5"] {
        assert!(decode(broken).is_err(), "{broken}");
    }
}

#[test]
fn without_its_id_a_request_is_dropped_and_counted() {
    let unnamed = message(&json!({ "input_tokens": { "intValue": 5 } }));
    let (facts, pass) = decode(&unnamed).unwrap();
    assert_eq!((facts, pass.skipped), (vec![], 1));
}

#[test]
fn counts_are_read_as_the_transcript_would_say_them() {
    let tokens = |attributes: Value| {
        let mut attributes = attributes;
        attributes["request_id"] = json!({ "stringValue": "req_1" });
        let (facts, pass) = decode(&message(&attributes)).unwrap();
        let [Fact::Request(request)] = &facts[..] else {
            panic!("one request");
        };
        (request.clone(), pass)
    };
    // From before the two kinds of cache writes were told apart. As OTLP has it, numbers of
    // 64 bits are texts.
    let (request, _) = tokens(json!({
        "cache_creation_tokens": { "intValue": "40" },
        "cache_creation_5m_tokens": { "intValue": 0 },
        "cache_creation_1h_tokens": { "intValue": 0 },
        "output_tokens": { "intValue": 7.5 },
    }));
    assert_eq!(request.tokens.cache_write_5m, Some(40));
    assert_eq!(request.tokens.cache_write_1h, Some(0));
    // Nothing says what came of it, so it must not stand in for an unfinished transcript.
    assert_eq!((request.tokens.output, request.finished), (None, false));
    assert_eq!(request.at, UtcMs(1_766_000_000_123));

    // A kind of token that a later version adds.
    let (request, pass) = tokens(json!({
        "output_tokens": { "intValue": 7 },
        "audio_tokens": { "intValue": 9 },
        "image_tokens": { "intValue": 0 },
    }));
    assert_eq!(pass.uncounted, ["audio_tokens".to_owned()].into());
    let kept = request.extras.get(&crate::provider(), "audio_tokens");
    assert_eq!(kept, Some(&json!(9)));
}

#[test]
fn an_event_without_a_time_is_from_when_it_came() {
    let message = message(&json!({ "request_id": { "stringValue": "req_1" } }));
    let message = message.replace("1766000000123456789", "0");
    assert_eq!(requests(&message)[0].at, RECEIVED);
}

#[test]
fn no_message_becomes_more_than_a_thousand_facts() {
    let one = message(&json!({ "request_id": { "stringValue": "req_1" } }));
    let mut many: Value = serde_json::from_str(&one).unwrap();
    let records = &mut many["resourceLogs"][0]["scopeLogs"][0]["logRecords"];
    let record = records[0].clone();
    *records = vec![record; 5_000].into();
    assert_eq!(requests(&many.to_string()).len(), 1_024);
}

#[test]
fn the_settings_are_for_logs_alone() {
    let token = pacer_ports::Secret::new("acme".to_owned());
    let settings = settings(7224, &token);
    let value = |name: &str| {
        settings
            .iter()
            .find(|(it, _)| *it == name)
            .unwrap()
            .1
            .clone()
    };
    assert_eq!(
        value("OTEL_EXPORTER_OTLP_LOGS_ENDPOINT"),
        "http://127.0.0.1:7224/v1/logs"
    );
    assert_eq!(
        value("OTEL_EXPORTER_OTLP_LOGS_HEADERS"),
        "Authorization=Bearer acme"
    );
    let names = settings.iter().map(|(name, _)| *name);
    assert_eq!(
        already_set(names.chain(["PATH", "ANTHROPIC_MODEL"])).len(),
        9
    );
    assert_eq!(already_set(["PATH", "HOTEL_X"]), [""; 0]);
}
