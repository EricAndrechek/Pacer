//! The answers of the API are the app's: `testdata/api/history.json` in a store of the
//! core, and beside each question what the app's own code answered from the same
//! (`PacerCore/Tests/PacerCoreTests/APIVectorTests.swift`).

#![allow(clippy::unwrap_used)]

mod common;

use pacer_daemon::Keep;
use pacer_daemon::answers::Answers;
use pacer_domain::Zone;

use common::Home;
use common::apps::is_as_the_app_has_it;
use common::history::{history, ms, names, stored};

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
        version: "0",
        zone: &Zone::utc(),
        now: ms(&history.now),
    };
    for (file, question) in &history.questions {
        let reply = pacer_daemon::reply(&answers, question).unwrap();
        assert_eq!(reply.status, 200, "{question}: {}", reply.body);
        is_as_the_app_has_it(&reply.body, file, question);
    }
}
