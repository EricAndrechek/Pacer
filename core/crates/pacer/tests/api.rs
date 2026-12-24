//! The answers of the API are the app's: `testdata/api/history.json` in a store of the
//! core, and beside each question what the app's own code answered from the same
//! (`PacerCore/Tests/PacerCoreTests/APIVectorTests.swift`).

#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use pacer_api::About;
use pacer_daemon::answers::Answers;
use pacer_daemon::{Hub, Keep, LimitsOnline, Parts, TokenFile, keep_port};
use pacer_domain::price::PriceFile;
use pacer_domain::settings::SettingName;
use pacer_domain::{Switcher, UtcMs, Zone};
use pacer_engine::Rules;
use pacer_ports::testing::ManualClock;
use pacer_ports::{Batch, Store, WriterRole};
use serde_json::json;

use common::apps::is_as_the_app_has_it;
use common::history::{history, ms, names, stored, testdata};
use common::ports::{free, get, is_closed};
use common::{Home, wait_for};

#[test]
fn every_question_is_answered_as_the_app_answers_it() {
    let history = history();
    let home = Home::new();
    let store = stored(&history, &home);
    let names = names();
    let answers = Answers {
        store: &store,
        names: &names,
        keep: &Keep::default(),
        lag: None,
        online: &LimitsOnline::default(),
        said_again: &[],
        version: "0",
        switcher: &Switcher::default,
        logins: None,
        zone: &Zone::utc(),
        now: ms(&history.now),
    };
    for (file, question) in &history.questions {
        let reply = pacer_daemon::reply(&answers, question).unwrap();
        assert_eq!(reply.status, 200, "{question}: {}", reply.body);
        is_as_the_app_has_it(&reply.body, file, question);
    }
}

/// What was written for the app's API, as a plugin for a Stream Deck, reads the same here: the
/// history that the app's own code answered from, asked at the port.
#[test]
fn every_question_at_the_port_is_answered_as_the_app_answers_it() {
    let (history, home, port) = (history(), Home::new(), free());
    let store = stored(&history, &home);
    let rules = Rules::new(&PriceFile::read(&testdata("prices/list.json")).unwrap());
    let (now, writer) = (ms(&history.now), store.id().clone());
    let on = json!({ "port": port });
    let batch = Batch {
        settings: vec![SettingName::ApiPort.change(Some(on), UtcMs(now.0 - 1), writer)],
        ..Batch::default()
    };
    let mut ledger = store.writer(WriterRole::Command).unwrap();
    ledger.apply(batch, &rules).unwrap();
    drop(ledger);
    let hub = Hub::new(Parts {
        store: Arc::new(store),
        clock: Arc::new(ManualClock::at(now)),
        zone: Box::new(|_| Zone::utc()),
        names: names(),
        about: About::new("0", "w1".to_owned(), &[]),
        token: TokenFile::of(&home.path("")),
        switcher: Box::new(Switcher::default),
        say: Box::new(|_| {}),
    });
    keep_port(&hub, Duration::from_millis(20)).unwrap();
    wait_for("the port", || !is_closed(port));
    for of_a_stream_deck in ["/v1/snapshot", "/v1/usage/daily?days=3", "/v1/usage/models"] {
        let mut asked = history.questions.values();
        assert!(asked.any(|question| question == of_a_stream_deck));
    }
    for (file, question) in &history.questions {
        let (status, body) = get(port, question, "Host: localhost\r\n");
        assert_eq!(status, 200, "{question}: {body}");
        is_as_the_app_has_it(&body, file, question);
    }
    hub.stop();
}
