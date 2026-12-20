use serde_json::{Value, json};

use super::*;

const FOLDER: &str = "/home/sam/.local/share/pacer/plugins";

fn step() -> Step {
    Step {
        program: "/home/sam/.local/share/pacer/bin/pacer-statusline".into(),
        data: "/home/sam/.local/share/pacer".into(),
    }
}

fn all() -> Wanted<'static> {
    Wanted {
        plugins: Plugin::ALL.to_vec(),
        off: vec![],
        folder: FOLDER.into(),
        step: Some(step()),
        sends: Sends::AsIs,
    }
}

fn readings() -> Wanted<'static> {
    Wanted {
        plugins: vec![Plugin::Readings],
        step: None,
        ..all()
    }
}

fn value(text: &str) -> Value {
    serde_json::from_str(text).expect("JSON")
}

/// Settings as people have them, each with a statusline of another shape.
fn of_people() -> Vec<String> {
    let lines = [
        json!({ "type": "command", "command": "~/.claude/statusline.sh", "padding": 0 }),
        json!({ "type": "command", "command": "input=$(cat); echo \"$input\" | jq -r '.model.id'" }),
        json!({ "padding": 1, "command": "bash -c 'date\n\techo \u{e4}\\n'", "type": "command" }),
        json!({ "type": "command", "command": "" }),
        json!({ "type": "command", "command": "exec /usr/bin/line" }),
        json!({ "type": "command", "command": "npx some-line@latest", "refreshInterval": 5 }),
    ];
    let mut texts: Vec<String> = [
        "",
        "\n",
        "{}",
        "{\n}\n",
        "{\"model\":\"opus\"}",
        "{ \"enabledPlugins\": { } }\n",
        "{\r\n\t\"enabledPlugins\": {\r\n\t\t\"acme@globex\": true\r\n\t},\r\n\t\"model\": \"opus\"\r\n}\r\n",
        "{\n  \"enabledPlugins\": {\"pacer@pacer\": true}\n}",
        "{\n  \"extraKnownMarketplaces\": {},\n  \"enabledPlugins\": {\"acme@globex\": false}\n}",
    ]
    .map(str::to_owned)
    .to_vec();
    for line in lines {
        let settings = json!({ "env": { "A": "b" }, "statusLine": line, "model": "opus" });
        texts.push(serde_json::to_string_pretty(&settings).expect("JSON"));
        texts.push(settings.to_string());
    }
    // As a person wrote it, with an escape that need not be one.
    texts.push(
        "{\n    \"statusLine\": {\"type\": \"command\", \"command\": \"\\u002fusr\\/bin/line\"}\n}"
            .into(),
    );
    texts
}

#[test]
fn what_is_added_comes_out_to_the_byte() {
    for text in of_people() {
        for wanted in [readings(), all()] {
            let change = add(&text, &wanted).expect(&text);
            let there = in_place(&change.text).expect("JSON");
            assert_eq!(there.plugins, wanted.plugins);
            assert_eq!(there.folder.as_deref(), Some(FOLDER));
            assert_eq!(there.step, wanted.step);

            let twice = add(&change.text, &wanted).expect("JSON");
            assert_eq!(twice, Change::of(&change.text), "{text}");

            let out = take_out(&change.text, &change.splices).expect("JSON");
            assert_eq!(out.text, text);
        }
    }
}

#[test]
fn the_rest_is_what_it_was() {
    for text in of_people().iter().filter(|text| text.contains("model")) {
        let mut new = value(&add(text, &all()).expect(text).text);
        let mut old = value(text);
        for settings in [&mut new, &mut old] {
            let settings = settings.as_object_mut().expect("an object");
            for key in [MARKETPLACES, PLUGINS] {
                settings.remove(key);
            }
            if let Some(line) = settings.get_mut(STATUSLINE).and_then(Value::as_object_mut) {
                line.remove(COMMAND);
            }
        }
        if old.get(STATUSLINE).is_none() {
            new.as_object_mut().expect("an object").remove(STATUSLINE);
        }
        assert_eq!(new, old);
    }
}

#[test]
fn a_second_time_adds_what_is_new_and_all_of_it_comes_out() {
    let text = "{\n  \"statusLine\": {\"type\": \"command\", \"command\": \"/usr/bin/line\"}\n}\n";
    let first = add(text, &readings()).expect("JSON");
    let second = add(&first.text, &all()).expect("JSON");
    assert!(second.text.contains(r#"pacer'; exec /usr/bin/line""#));
    let made = [first.splices, second.splices].concat();
    assert_eq!(take_out(&second.text, &made).expect("JSON").text, text);
}

#[test]
fn what_the_person_changed_since_stays() {
    let text = "{\n  \"model\": \"opus\",\n  \"statusLine\": {\n    \"type\": \"command\",\n    \"command\": \"~/line.sh\"\n  }\n}\n";
    let change = add(text, &all()).expect("JSON");
    // Moved, so that nothing is where it was put.
    let moved = change.text.replacen("opus", "sonnet-something", 1);
    for made in [&change.splices[..], &[]] {
        let out = take_out(&moved, made).expect("JSON").text;
        let out = out.replace("exec ~", "~");
        assert_eq!(out, text.replace("opus", "sonnet-something"));
    }
    let exec = take_out(&moved, &change.splices).expect("JSON").text;
    assert!(exec.contains("\"command\": \"~/line.sh\""));

    // Another plugin, another marketplace and another line of their own.
    let more = moved
        .replace(
            "\"pacer-readings@pacer-local\": true",
            "\"acme@globex\": true,\n    \"pacer-readings@pacer-local\": false",
        )
        .replace(
            "\"extraKnownMarketplaces\": {",
            "\"extraKnownMarketplaces\": {\n    \"globex\": {\"source\": {\"source\": \"github\", \"repo\": \"globex/acme\"}},",
        )
        .replace("exec ~/line.sh", "date");
    let out = value(&take_out(&more, &change.splices).expect("JSON").text);
    let globex = json!({ "source": { "source": "github", "repo": "globex/acme" } });
    assert_eq!(
        out,
        json!({
            "model": "sonnet-something",
            "statusLine": { "type": "command", "command": "date" },
            "extraKnownMarketplaces": { "globex": globex },
            "enabledPlugins": { "acme@globex": true },
        })
    );

    // They took the step out themselves, or changed it into something else.
    let without = moved.replace("[ -x '", "[ -f '");
    let out = take_out(&without, &change.splices).expect("JSON").text;
    assert!(out.contains("[ -f '") && !out.contains(MARKETPLACE));
}

#[test]
fn a_plugin_that_was_turned_off_is_turned_on_and_later_gone() {
    let text = "{\n  \"enabledPlugins\": {\n    \"pacer-readings@pacer-local\": false\n  }\n}\n";
    let change = add(text, &readings()).expect("JSON");
    let found = in_place(&change.text).expect("JSON");
    assert_eq!((found.plugins.len(), found.turned_off.len()), (1, 0));
    let out = take_out(&change.text, &change.splices).expect("JSON");
    assert_eq!(out.text, "{}\n");
}

#[test]
fn a_plugin_that_somebody_turned_off_is_not_taken_out() {
    let text = "{\n  \"enabledPlugins\": {\n    \"pacer-readings@pacer-local\": false\n  }\n}\n";
    assert_eq!(take_out(text, &[]).expect("JSON").text, text);
}

#[test]
fn another_data_folder_takes_the_place_of_the_first() {
    let text = "{\"statusLine\":{\"type\":\"command\",\"command\":\"date; ls\"}}";
    let first = add(text, &all()).expect("JSON");
    let moved = Wanted {
        folder: "/data/pacer/plugins".into(),
        step: Some(Step {
            program: "/data/pacer/bin/pacer-statusline".into(),
            data: "/data/pacer".into(),
        }),
        ..all()
    };
    let second = add(&first.text, &moved).expect("JSON");
    assert!(!second.text.contains("/home/sam"));
    assert!(second.text.contains("'/data/pacer'; date; ls\""));
    assert_eq!(in_place(&second.text).expect("JSON").step, moved.step);
    assert_eq!(take_out(&second.text, &[]).expect("JSON").text, text);
}

#[test]
fn a_statusline_that_became_nothing_is_left_as_it_is_and_the_rest_comes_out() {
    let text = "{\n  \"model\": \"opus\",\n  \"statusLine\": {\"type\": \"command\", \"command\": \"~/line.sh\"}\n}\n";
    let change = add(text, &all()).expect("JSON");
    assert!(change.text.contains("pacer-statusline"));
    for line in [
        "null",
        "{}",
        "\"date\"",
        "{\"type\": \"command\"}",
        "{\"type\": \"command\", \"command\": [\"date\"]}",
        "{\"type\": \"native\", \"command\": \"date\"}",
    ] {
        // Claude Code wrote the file anew, with what it makes of the line.
        let start = change.text.find("\"statusLine\"").expect("the line");
        // Its object has no brace of its own inside.
        let end = change.text[start..].find('}').expect("its end") + start + 1;
        let now = format!(
            "{}\"statusLine\": {line}{}",
            &change.text[..start],
            &change.text[end..]
        );
        for made in [&change.splices[..], &[]] {
            let out = take_out(&now, made).expect("it comes out").text;
            assert!(!out.contains(MARKETPLACE), "{line}: {out}");
            assert!(!out.contains(PLUGINS), "{line}: {out}");
            assert_eq!(
                value(&out),
                json!({ "model": "opus", "statusLine": value(line) }),
                "{line}"
            );
        }
    }
}

#[test]
fn what_is_not_understood_is_refused() {
    let refused = |text: &str| add(text, &all()).expect_err(text);
    assert!(matches!(
        refused("{\"a\": 1 /* mine */}"),
        Unusable::NotJson { .. }
    ));
    assert_eq!(
        refused("{\"enabledPlugins\": []}"),
        Unusable::NotAnObject(PLUGINS.into())
    );
    for line in [
        "\"date\"",
        "null",
        "{}",
        "{\"type\": \"command\"}",
        "{\"type\": \"command\", \"command\": [\"date\"]}",
        "{\"type\": \"native\", \"command\": \"date\"}",
    ] {
        let text = format!("{{\"statusLine\": {line}}}");
        assert_eq!(refused(&text), Unusable::StatusLine);
        // The plugins need nothing from it.
        assert!(add(&text, &readings()).is_ok());
    }
    assert_eq!(
        refused("{\"statusLine\": {}, \"statusLine\": {}}"),
        Unusable::Twice(STATUSLINE.into())
    );
}

#[test]
fn what_is_shown_is_what_is_added() {
    for text in of_people() {
        for wanted in [readings(), all()] {
            let text = if text.trim().is_empty() { "{}" } else { &text };
            let there = in_place(text).expect("JSON");
            let entries = wanted.entries(&there);
            let shown = value(&format!("{{{}}}", entries.join(",")));
            let mut whole = value(text);
            for (key, new) in shown.as_object().expect("an object") {
                match whole.get_mut(key).and_then(Value::as_object_mut) {
                    Some(there) => there.extend(new.as_object().expect("an object").clone()),
                    None => whole[key] = new.clone(),
                }
            }
            if let (Some(command), Some(step)) = (there.own_line, &wanted.step) {
                whole[STATUSLINE][COMMAND] = (step.before(&command) + &command).into();
            }
            let change = add(text, &wanted).expect("JSON");
            assert_eq!(value(&change.text), whole, "{text}");
            assert!(
                wanted
                    .entries(&in_place(&change.text).expect("JSON"))
                    .is_empty()
            );
        }
    }
}

#[test]
fn a_plugin_is_turned_off_again_and_leaves_nothing() {
    let off = Wanted {
        off: vec![Plugin::Agents],
        ..readings()
    };
    for text in of_people() {
        let on = add(&text, &all()).expect("JSON");
        let there = in_place(&on.text).expect("JSON");
        assert_eq!(
            off.entries(&there),
            ["\"enabledPlugins\": { \"pacer-agents@pacer-local\": false }"]
        );
        let change = add(&on.text, &off).expect("JSON");
        let there = in_place(&change.text).expect("JSON");
        assert_eq!(there.plugins, [Plugin::Readings]);
        assert_eq!(there.turned_off, [Plugin::Agents]);
        assert!(there.step.is_some());
        let made = [on.splices, change.splices].concat();
        assert_eq!(take_out(&change.text, &made).expect("JSON").text, text);
        // Where it never was, there is nothing to say of it.
        assert_eq!(add(&text, &off), add(&text, &readings()));
    }
}

#[test]
fn the_same_plugin_from_github_does_not_run_beside_ours() {
    let text = r#"{"enabledPlugins":{"pacer@pacer":true}}"#;
    let there = in_place(text).expect("JSON");
    assert!(there.from_github && !there.is_any());
    let entries = all().entries(&there).concat();
    assert!(entries.contains(r#""pacer@pacer": false"#), "{entries}");
    let new = value(&add(text, &all()).expect("JSON").text);
    assert_eq!(new[PLUGINS]["pacer@pacer"], false);
    // The other plugin has nothing to do with it.
    let new = value(&add(text, &readings()).expect("JSON").text);
    assert_eq!(new[PLUGINS]["pacer@pacer"], true);
}

#[test]
fn what_is_in_place_is_seen() {
    let text = r#"{
        "env": { "PACER_DATA_DIR": "/data/pacer" },
        "enabledPlugins": { "pacer-readings@pacer-local": false, "pacer-agents@pacer-local": true },
        "statusLine": { "type": "command", "command": "date" }
    }"#;
    let found = in_place(text).expect("JSON");
    assert_eq!(found.plugins, [Plugin::Agents]);
    assert_eq!(found.turned_off, [Plugin::Readings]);
    assert_eq!(found.data_dir.as_deref(), Some("/data/pacer"));
    assert_eq!(found.own_line.as_deref(), Some("date"));
    assert!(found.step.is_none() && found.is_any());
    assert!(!in_place("{}").expect("JSON").is_any());
    assert!(in_place("{").is_err());
}
