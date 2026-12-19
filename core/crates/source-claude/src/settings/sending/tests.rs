use serde_json::{Value, json};

use super::super::{Change, ENV, Sends, Wanted, add, in_place, take_out};
use super::*;

/// With all that a path may have which a shell would read as something else.
const FILE: &str = "/home/sam/own place/it's $(here)/pacer-headers.json";
const COMMAND: &str =
    "cat '/home/sam/own place/it'\\''s $(here)/pacer-headers.json' 2>/dev/null || echo '{}'";

fn to(port: u16, headers: &str) -> Wanted<'_> {
    Wanted {
        sends: Sends::To(Address { port, headers }),
        ..Wanted::default()
    }
}

fn nowhere() -> Wanted<'static> {
    Wanted {
        sends: Sends::Nowhere,
        ..Wanted::default()
    }
}

fn with(env: &Value) -> String {
    let settings = json!({ "model": "opus", "env": env });
    serde_json::to_string_pretty(&settings).unwrap()
}

fn env(text: &str) -> Value {
    value(text)["env"].clone()
}

fn value(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

#[test]
fn they_are_for_logs_alone_and_come_out_to_the_byte() {
    for text in [
        "",
        "{}",
        "{\"model\":\"opus\"}",
        "{\n  \"env\": {}\n}\n",
        "{\n\t\"env\": {\n\t\t\"ANTHROPIC_MODEL\": \"opus\"\n\t},\n\t\"model\": \"opus\"\n}",
    ] {
        let change = add(text, &to(7224, FILE)).unwrap();
        assert_eq!(value(&change.text)[HEADERS], COMMAND);
        let new = env(&change.text);
        for (name, value) in [
            (ENABLE, "1"),
            (
                "OTEL_EXPORTER_OTLP_LOGS_ENDPOINT",
                "http://127.0.0.1:7224/v1/logs",
            ),
        ] {
            assert_eq!(new[name], value);
        }
        // Every one that could move a person's own metrics or traces has their name in it.
        let general = new.as_object().unwrap().keys();
        let general = general.filter(|name| name.starts_with("OTEL_") && !name.contains("_LOGS_"));
        assert_eq!(general.collect::<Vec<_>>(), ["OTEL_METRICS_EXPORTER"]);
        assert_eq!(new["OTEL_METRICS_EXPORTER"], "none");

        let there = in_place(&change.text).unwrap();
        assert_eq!(there.sending.to, Some(7224));
        assert!(there.is_any() && !there.sending.is_somebody_elses());
        let twice = add(&change.text, &to(7224, FILE)).unwrap();
        assert_eq!(twice, Change::of(&change.text));
        let out = take_out(&change.text, &change.splices).unwrap();
        assert_eq!(out.text, text);

        // Off again, and out to the byte all the same.
        let off = add(&change.text, &nowhere()).unwrap();
        assert!(!in_place(&off.text).unwrap().is_any());
        let made = [change.splices, off.splices].concat();
        let on = add(&off.text, &to(7224, FILE)).unwrap();
        let made = [made, on.splices].concat();
        assert_eq!(take_out(&on.text, &made).unwrap().text, text);
    }
}

#[test]
fn what_is_shown_is_what_is_added() {
    let wanted = to(7224, FILE);
    let shown = wanted.entries(&in_place("{}").unwrap());
    let shown = value(&format!("{{{}}}", shown.join(",")));
    assert_eq!(shown, value(&add("{}", &wanted).unwrap().text));
}

#[test]
fn a_command_is_pacers_only_if_pacer_would_write_it() {
    assert_eq!(file_of(&command(FILE)).as_deref(), Some(FILE));
    for theirs in [
        "/usr/local/bin/headers",
        "cat '/home/sam/headers.json' 2>/dev/null || echo '{}'",
        "cat '/home/sam/not-pacer-headers.json' 2>/dev/null || echo '{}'",
        "cat '/home/sam/pacer-headers.json'",
        "cat '/home/sam/pacer-headers.json' 2>/dev/null || echo '{}'; date",
        "cat '/home/sam/pacer-headers.json",
    ] {
        assert_eq!(file_of(theirs), None, "{theirs}");
    }
}

#[test]
fn what_somebody_has_set_up_stays_as_it_is() {
    for theirs in [
        json!({ ENABLE: "0" }),
        json!({ ENABLE: 1 }),
        json!({ ENABLE: "1", "OTEL_METRICS_EXPORTER": "otlp" }),
        json!({ "OTEL_EXPORTER_OTLP_ENDPOINT": "https://otel.example", "A": "b" }),
        // Another program of this machine, with another door.
        json!({ ENDPOINT: "http://127.0.0.1:4318/v1/logs", "OTEL_LOGS_EXPORTER": "otlp" }),
    ]
    .map(|env| with(&env))
    .into_iter()
    .chain([
        json!({ HEADERS: "/usr/local/bin/headers" }).to_string(),
        json!({ HEADERS: 1 }).to_string(),
    ]) {
        let text = theirs;
        assert!(in_place(&text).unwrap().sending.is_somebody_elses());
        for wanted in [to(7224, FILE), nowhere()] {
            assert_eq!(add(&text, &wanted).unwrap(), Change::of(&text));
            assert!(wanted.entries(&in_place(&text).unwrap()).is_empty());
        }
        assert_eq!(take_out(&text, &[]).unwrap(), Change::of(&text));
    }
    let other = in_place(&with(&json!({ "HOTEL": "x" }))).unwrap().sending;
    assert!(!other.is_somebody_elses());
}

#[test]
fn what_the_person_changed_since_stays() {
    let first = add("{}", &to(7224, FILE)).unwrap().text;
    let mut changed = value(&first);
    changed[ENV]["OTEL_EXPORTER_OTLP_LOGS_TIMEOUT"] = "900".into();
    changed[ENV]["OTEL_METRICS_EXPORTER"] = "otlp".into();
    changed[ENV]["OTEL_EXPORTER_OTLP_METRICS_ENDPOINT"] = "https://otel.example".into();
    changed[ENV].as_object_mut().unwrap().remove(ENABLE);
    // It is Pacer's still, and only what is gone comes back.
    let again = add(&changed.to_string(), &to(7224, FILE)).unwrap();
    changed[ENV][ENABLE] = "1".into();
    assert_eq!(value(&again.text), changed);
    let out = take_out(&again.text, &[]).unwrap();
    let left = json!({ "env": {
        "OTEL_EXPORTER_OTLP_LOGS_TIMEOUT": "900",
        "OTEL_METRICS_EXPORTER": "otlp",
        "OTEL_EXPORTER_OTLP_METRICS_ENDPOINT": "https://otel.example",
    } });
    assert_eq!(value(&out.text), left);

    // Their logs go to them now. Pacer's token is for nobody else, so the command goes.
    changed[ENV][ENDPOINT] = "https://otel.example/v1/logs".into();
    let text = changed.to_string();
    assert!(in_place(&text).unwrap().sending.is_somebody_elses());
    changed.as_object_mut().unwrap().remove(HEADERS);
    for out in [take_out(&text, &[]), add(&text, &nowhere())] {
        assert_eq!(value(&out.unwrap().text), changed);
    }

    // There is one command for all that Claude Code sends, and they need another one.
    let mut changed = value(&first);
    changed[HEADERS] = "/usr/local/bin/headers".into();
    let text = changed.to_string();
    let there = in_place(&text).unwrap().sending;
    assert!(there.is_somebody_elses());
    assert_eq!(there.other.as_deref(), Some(HEADERS));
    let left = json!({ HEADERS: "/usr/local/bin/headers" });
    for out in [take_out(&text, &[]), add(&text, &nowhere())] {
        assert_eq!(value(&out.unwrap().text), left);
    }
}

#[test]
fn another_port_or_folder_takes_the_place_of_the_first() {
    let first = add("{}", &to(7224, FILE)).unwrap();
    let new = "/srv/globex/pacer-headers.json";
    let second = add(&first.text, &to(7301, new)).unwrap();
    assert!(!second.text.contains("sam") && !second.text.contains("7224"));
    assert_eq!(in_place(&second.text).unwrap().sending.to, Some(7301));
    let made = [first.splices, second.splices].concat();
    assert_eq!(take_out(&second.text, &made).unwrap().text, "{}");
    assert_eq!(take_out(&second.text, &[]).unwrap().text, "{}");
}
