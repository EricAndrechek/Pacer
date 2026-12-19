use serde_json::{Value, json};

use super::super::{Change, Sends, Wanted, add, in_place, take_out};
use super::*;

fn token(name: &str) -> Secret {
    Secret::new(format!("{TOKEN}{name}"))
}

fn to(port: u16, token: &Secret) -> Wanted<'_> {
    Wanted {
        sends: Sends::To(Address { port, token }),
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
    serde_json::from_str::<Value>(text).unwrap()["env"].clone()
}

#[test]
fn they_are_for_logs_alone_and_come_out_to_the_byte() {
    let token = token("acme");
    for text in [
        "",
        "{}",
        "{\"model\":\"opus\"}",
        "{\n  \"env\": {}\n}\n",
        "{\n\t\"env\": {\n\t\t\"ANTHROPIC_MODEL\": \"opus\"\n\t},\n\t\"model\": \"opus\"\n}",
    ] {
        let change = add(text, &to(7224, &token)).unwrap();
        let new = env(&change.text);
        for (name, value) in [
            (ENABLE, "1"),
            (
                "OTEL_EXPORTER_OTLP_LOGS_ENDPOINT",
                "http://127.0.0.1:7224/v1/logs",
            ),
            (
                "OTEL_EXPORTER_OTLP_LOGS_HEADERS",
                "Authorization=Bearer pacer-acme",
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
        let twice = add(&change.text, &to(7224, &token)).unwrap();
        assert_eq!(twice, Change::of(&change.text));
        let out = take_out(&change.text, &change.splices).unwrap();
        assert_eq!(out.text, text);

        // Off again, and out to the byte all the same.
        let off = add(&change.text, &nowhere()).unwrap();
        assert!(!in_place(&off.text).unwrap().is_any());
        let made = [change.splices, off.splices].concat();
        let on = add(&off.text, &to(7224, &token)).unwrap();
        let made = [made, on.splices].concat();
        assert_eq!(take_out(&on.text, &made).unwrap().text, text);
    }
}

#[test]
fn what_is_shown_has_the_token_only_in_part() {
    let token = token("acme");
    let wanted = to(7224, &token);
    let there = in_place("{}").unwrap();
    let [shown] = &wanted.entries(&there)[..] else {
        panic!("one entry")
    };
    assert!(shown.contains("\"Authorization=Bearer pacer-…\"") && !shown.contains("acme"));
    let shown: Value = serde_json::from_str(&format!("{{{shown}}}")).unwrap();
    let mut added = env(&add("{}", &wanted).unwrap().text);
    added[HEADERS] = "Authorization=Bearer pacer-…".into();
    assert_eq!(shown["env"], added);
    // Nor anywhere that a file's state may be printed.
    let there = in_place(&add("{}", &wanted).unwrap().text).unwrap();
    assert!(!format!("{there:?}").contains("acme"));
}

#[test]
fn what_somebody_has_set_up_stays_as_it_is() {
    let token = token("acme");
    for theirs in [
        json!({ ENABLE: "0" }),
        json!({ ENABLE: 1 }),
        json!({ ENABLE: "1", "OTEL_METRICS_EXPORTER": "otlp" }),
        json!({ "OTEL_EXPORTER_OTLP_ENDPOINT": "https://otel.example", "A": "b" }),
        // Another program of this machine, with another door.
        json!({ ENDPOINT: "http://127.0.0.1:4318/v1/logs", HEADERS: "Authorization=Bearer x" }),
    ] {
        let text = with(&theirs);
        assert!(in_place(&text).unwrap().sending.is_somebody_elses());
        for wanted in [to(7224, &token), nowhere()] {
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
    let token = token("acme");
    let mut changed = env(&add("{}", &to(7224, &token)).unwrap().text);
    changed["OTEL_EXPORTER_OTLP_LOGS_TIMEOUT"] = "900".into();
    changed["OTEL_METRICS_EXPORTER"] = "otlp".into();
    changed["OTEL_EXPORTER_OTLP_METRICS_ENDPOINT"] = "https://otel.example".into();
    changed.as_object_mut().unwrap().remove(ENABLE);
    let text = with(&changed);
    // It is Pacer's still, and only what is gone comes back.
    let again = add(&text, &to(7224, &token)).unwrap();
    changed[ENABLE] = "1".into();
    assert_eq!(env(&again.text), changed);
    let out = take_out(&again.text, &[]).unwrap();
    let left = json!({
        "OTEL_EXPORTER_OTLP_LOGS_TIMEOUT": "900",
        "OTEL_METRICS_EXPORTER": "otlp",
        "OTEL_EXPORTER_OTLP_METRICS_ENDPOINT": "https://otel.example",
    });
    assert_eq!(env(&out.text), left);

    // Their logs go to them now. Pacer's token is all of it that has to go.
    changed[ENDPOINT] = "https://otel.example/v1/logs".into();
    let text = with(&changed);
    assert!(in_place(&text).unwrap().sending.is_somebody_elses());
    changed.as_object_mut().unwrap().remove(HEADERS);
    assert_eq!(env(&take_out(&text, &[]).unwrap().text), changed);
}

#[test]
fn another_port_or_token_takes_the_place_of_the_first() {
    let (old, new) = (token("acme"), token("globex"));
    let first = add("{}", &to(7224, &old)).unwrap();
    let second = add(&first.text, &to(7301, &new)).unwrap();
    assert!(!second.text.contains("acme") && !second.text.contains("7224"));
    assert_eq!(in_place(&second.text).unwrap().sending.to, Some(7301));
    let made = [first.splices, second.splices].concat();
    assert_eq!(take_out(&second.text, &made).unwrap().text, "{}");
    assert_eq!(take_out(&second.text, &[]).unwrap().text, "{}");
}
