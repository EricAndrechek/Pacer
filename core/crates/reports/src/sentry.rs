//! Crashes and problems in the form Sentry takes: an "envelope" of three lines of JSON.
//! Written here and not by Sentry's own library, which adds things about the machine that
//! nobody asked for, and a second way to the network.

use serde_json::{Map, Value, json};

use crate::crash::Crash;
use crate::feedback::Feedback;
use crate::machine::Machine;
use crate::problem::Noticed;
use crate::scrub::clean_all;
use crate::time::rfc3339;
use crate::words::Function;

/// Where they go: `https://KEY@HOST/PROJECT`, which Sentry calls a DSN. Its key is public.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sentry {
    key: String,
    pub url: String,
}

impl Sentry {
    pub fn read(dsn: &str) -> Option<Self> {
        let (key, rest) = dsn.trim().strip_prefix("https://")?.split_once('@')?;
        let (host, project) = rest.split_once('/')?;
        let is_word =
            |text: &str| !text.is_empty() && text.bytes().all(|it| it.is_ascii_alphanumeric());
        (is_word(key) && is_word(project) && !host.is_empty()).then(|| Self {
            key: key.to_owned(),
            url: format!("https://{host}/api/{project}/envelope/"),
        })
    }

    pub fn auth(&self) -> String {
        format!(
            "Sentry sentry_version=7, sentry_client=pacer-core/1, sentry_key={}",
            self.key
        )
    }
}

/// `id` is the message's, and the same when it is sent again. `who` is the random id that
/// tells ten crashes of one computer from one of ten.
///
/// Whatever is in `event`, this is the one way out but for [`said`], and here it is cleaned.
/// Both ids are ours, and look like those that are taken out.
pub fn envelope(id: &str, who: &str, event: Value, home: &str) -> Vec<u8> {
    written(id, who, "event", clean_all(event, home))
}

/// The same for what somebody says. Their text has a cleaning of its own: more than a
/// sentence of it may go out.
pub fn said(id: &str, who: &str, said: &Feedback, machine: &Machine, home: &str) -> Vec<u8> {
    let mut event = common(said.at.0, said.version.text(), machine, "info");
    if let Some(verdict) = said.verdict {
        event["tags"]["last_verdict"] = json!(verdict.word());
    }
    let mut event = clean_all(event, home);
    event["contexts"]["feedback"] = json!({ "message": said.text(home), "source": "cli" });
    written(id, who, "feedback", event)
}

fn written(id: &str, who: &str, kind: &str, mut event: Value) -> Vec<u8> {
    let id = id.replace('-', "");
    event["event_id"] = json!(id);
    event["user"] = json!({ "id": who });
    let event = event.to_string();
    let item = json!({ "type": kind, "length": event.len() });
    format!("{}\n{item}\n{event}\n", json!({ "event_id": id })).into_bytes()
}

pub fn crash(crash: &Crash, machine: &Machine) -> Value {
    let place = crash.place.as_ref();
    let at = place.map(|place| format!("{}:{}", place.file.text(), place.line));
    let at = at.unwrap_or_else(|| "a place that is not known".to_owned());
    // The outermost first.
    let name = |function: &Function| json!({ "function": function.text(), "in_app": true });
    let mut frames: Vec<_> = crash.stack.iter().rev().map(name).collect();
    if let Some(place) = place {
        if frames.is_empty() {
            frames.push(json!({ "in_app": true }));
        }
        if let Some(last) = frames.last_mut() {
            last["filename"] = json!(place.file.text());
            last["lineno"] = json!(place.line);
        }
    }
    let mut event = common(crash.at.0, crash.version.text(), machine, "fatal");
    event["tags"]["command"] = json!(crash.command.word());
    event["tags"]["thread"] = json!(crash.thread.word());
    event["extra"] = json!({ "seconds_after_start": crash.after });
    event["exception"] = json!({ "values": [{
        "type": "panic",
        "value": format!("{} at {at}", crash.wrong.word()),
        "mechanism": { "type": "panic", "handled": false },
        "stacktrace": { "frames": frames },
    }] });
    event
}

pub fn problem(noticed: &Noticed, machine: &Machine) -> Value {
    let problem = &noticed.problem;
    let mut event = common(noticed.at.0, noticed.version.text(), machine, "warning");
    event["logentry"] = json!({ "formatted": problem.sentence() });
    event["fingerprint"] = json!(problem.fingerprint());
    let details = problem.details();
    // What can be looked for, and all of it.
    let is_tag = |(_, value): &(&String, &Value)| value.is_string() || value.is_number();
    let tags = details.iter().filter(is_tag);
    for (name, value) in tags {
        event["tags"][name] = value.clone();
    }
    event["extra"] = Value::Object(details);
    event
}

fn common(at: i64, version: &str, machine: &Machine, level: &str) -> Value {
    let tags = serde_json::to_value(machine).unwrap_or_else(|_| Value::Object(Map::new()));
    json!({
        "timestamp": rfc3339(pacer_domain::UtcMs(at)),
        "platform": "other",
        "level": level,
        "release": format!("pacer-core@{version}"),
        "environment": "production",
        "contexts": { "os": { "name": machine.system() } },
        "tags": tags,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{a_crash, a_feedback, a_machine, a_problem};

    #[test]
    fn an_address_has_a_key_a_host_and_a_project() {
        let sentry = Sentry::read("https://abc123@o1.ingest.example.io/42\n").unwrap();
        assert_eq!(sentry.url, "https://o1.ingest.example.io/api/42/envelope/");
        assert!(sentry.auth().ends_with("sentry_key=abc123"));
        for wrong in [
            "",
            "http://abc@host/1",
            "https://host/1",
            "https://abc@host",
            "https://@host/1",
            "https://abc@host/",
            "https://abc@/1",
            "https://abc@host/1/2",
        ] {
            assert_eq!(Sentry::read(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn a_crash_is_three_lines_and_says_where() {
        let event = crash(&a_crash(), &a_machine());
        let letter = envelope(
            "0a1b2c3d-4e5f-4061-8293-a4b5c6d7e8f9",
            "who",
            event,
            "/home/alice",
        );
        let letter = String::from_utf8(letter).unwrap();
        let lines: Vec<_> = letter.lines().collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(
            lines[0],
            r#"{"event_id":"0a1b2c3d4e5f40618293a4b5c6d7e8f9"}"#
        );
        let item: Value = serde_json::from_str(lines[1]).unwrap();
        assert_eq!(item["length"], lines[2].len());
        let event: Value = serde_json::from_str(lines[2]).unwrap();
        assert_eq!(event["event_id"], "0a1b2c3d4e5f40618293a4b5c6d7e8f9");
        assert_eq!(event["release"], "pacer-core@0.1.0");
        assert_eq!(event["tags"]["distribution"], "debian");
        let wrong = &event["exception"]["values"][0];
        assert_eq!(
            wrong["value"],
            "a list ended before its index at crates/daemon/src/follow.rs:123"
        );
        let expected = json!([
            { "function": "pacer::main", "in_app": true },
            {
                "function": "pacer_daemon::follow::follow",
                "in_app": true,
                "filename": "crates/daemon/src/follow.rs",
                "lineno": 123,
            },
        ]);
        assert_eq!(wrong["stacktrace"]["frames"], expected);
    }

    #[test]
    fn a_crash_without_names_still_says_where() {
        let nameless = Crash {
            stack: vec![],
            ..a_crash()
        };
        let event = crash(&nameless, &a_machine());
        let frames = &event["exception"]["values"][0]["stacktrace"]["frames"];
        assert_eq!(frames.as_array().unwrap().len(), 1);
        assert_eq!(frames[0]["lineno"], 123);
        let nowhere = Crash {
            place: None,
            ..nameless
        };
        let event = crash(&nowhere, &a_machine());
        let wrong = &event["exception"]["values"][0];
        assert_eq!(
            wrong["value"],
            "a list ended before its index at a place that is not known"
        );
        assert_eq!(wrong["stacktrace"]["frames"], json!([]));
    }

    #[test]
    fn what_somebody_says_is_in_the_form_for_feedback() {
        let id = "0a1b2c3d-4e5f-4061-8293-a4b5c6d7e8f9";
        let letter = said(id, "who", &a_feedback(), &a_machine(), "/home/alice");
        let letter = String::from_utf8(letter).unwrap();
        let lines: Vec<_> = letter.lines().collect();
        let item: Value = serde_json::from_str(lines[1]).unwrap();
        assert_eq!(item["type"], "feedback");
        assert_eq!(item["length"], lines[2].len());
        let event: Value = serde_json::from_str(lines[2]).unwrap();
        assert_eq!(event["event_id"], "0a1b2c3d4e5f40618293a4b5c6d7e8f9");
        assert_eq!(event["user"]["id"], "who");
        assert_eq!(event["tags"]["last_verdict"], "go");
        let text = event["contexts"]["feedback"]["message"].as_str().unwrap();
        // More than a sentence, which is all that any other text may be.
        assert!(text.len() > 300, "{text}");
        assert!(text.starts_with("pacer gate said GO in ~/acme"), "{text}");
    }

    #[test]
    fn a_problem_is_one_issue_for_everybody_who_has_it() {
        let event = problem(&a_problem(), &a_machine());
        assert_eq!(event["logentry"]["formatted"], "The store cannot be used");
        assert_eq!(event["level"], "warning");
        assert_eq!(event["tags"]["why"], "failed");
        assert_eq!(event["tags"]["code"], 14);
        assert_eq!(event["fingerprint"][1], "store");
    }
}
