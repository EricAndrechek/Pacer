//! That the old store and a transcript speak of the same requests, and what counts when both
//! have one.

// A helper that fails is a failed test.
#![allow(clippy::unwrap_used)]

mod common;

use pacer_domain::{
    Extras, Fact, ModelId, Request, RequestId, SessionId, SourceId, TRANSCRIPT, Tokens, UtcMs,
    WriterId,
};
use pacer_ports::{Dim, UsageQuery, Views};
use serde_json::Value;

use common::{Mac, NOON};

/// The requests and their output, as every page counts them.
fn counted(mac: &Mac) -> (u64, u64) {
    let query = UsageQuery {
        by: vec![Dim::Provider],
        ..UsageQuery::default()
    };
    let rows = mac.store.usage(&query).unwrap().value;
    rows.iter().fold((0, 0), |(requests, output), row| {
        (
            requests + row.usage.requests,
            output + row.usage.tokens.output.sum,
        )
    })
}

/// Only these rows, with these numbers of output.
fn rows(mac: &Mac, rows: &[(&str, u64)]) {
    mac.change("DELETE FROM ZTOKENSAMPLE");
    for (row, (key, output)) in (1..).zip(rows) {
        mac.change(&format!(
            "INSERT INTO ZTOKENSAMPLE (Z_PK, ZDEDUPKEY, ZSAMPLEDAT, ZSESSIONID, ZMODEL, \
             ZINPUTTOKENS, ZOUTPUTTOKENS, ZCACHEREADTOKENS, ZCACHECREATION5MTOKENS, \
             ZCACHECREATION1HTOKENS) VALUES ({row}, '{key}', 794577600, 's0', 'model-a', 10, \
             {output}, 0, 0, 0)"
        ));
    }
}

fn read(source: &str, message: Option<&str>, of: &str, output: u64, finished: bool) -> Fact {
    let id = RequestId::new(of, message.map(str::to_owned));
    let known = Request {
        provider: pacer_source_claude::provider(),
        writer: WriterId::new("this-mac"),
        other_writers: vec![],
        source: SourceId::new(source),
        reader: 1,
        at: UtcMs(NOON),
        id,
        session: Some(SessionId::new("s0")),
        other_sessions: vec![],
        turn: None,
        model: Some(ModelId::new("model-a")),
        folder: None,
        other_folders: vec![],
        login: None,
        client: None,
        finished,
        tokens: Tokens {
            input: Some(10),
            output: Some(output),
            ..Tokens::default()
        },
        speed: None,
        region: None,
        cost: None,
        extras: Extras::default(),
    };
    known.into()
}

#[test]
fn a_key_counts_the_calls_of_an_answer_as_a_transcript_does() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../../../testdata/mac-store/keys.json")).unwrap();
    assert!(cases.len() >= 9);
    for case in &cases {
        let why = case["why"].as_str().unwrap();
        // What the core makes of the line, and what it makes of the rows that the app made of
        // it. That the app does is in its own tests, with the same file.
        let there = Mac::without_transcripts();
        there.transcript("s1", &[format!("{}\n", case["line"])]);
        let here = Mac::without_transcripts();
        here.change("DELETE FROM ZTOKENSAMPLE");
        for (row, kept) in (1..).zip(case["kept"].as_array().unwrap()) {
            let (key, model) = (
                kept["key"].as_str().unwrap(),
                kept["model"].as_str().unwrap(),
            );
            here.change(&format!(
                "INSERT INTO ZTOKENSAMPLE (Z_PK, ZDEDUPKEY, ZSAMPLEDAT, ZSESSIONID, ZMODEL, \
                 ZINPUTTOKENS, ZOUTPUTTOKENS, ZCACHEREADTOKENS, ZCACHECREATION5MTOKENS, \
                 ZCACHECREATION1HTOKENS) VALUES ({row}, '{key}', 794404800, 's1', '{model}', \
                 0, {}, 0, 0, 0)",
                kept["output"]
            ));
        }
        here.take_in();
        let said = |mac: &Mac| {
            let requests = mac.facts().into_iter().filter_map(|fact| match fact {
                Fact::Request(request) => Some((request.id, request.model, request.tokens.output)),
                _ => None,
            });
            let mut requests: Vec<(RequestId, Option<ModelId>, Option<u64>)> = requests.collect();
            requests.sort_by_key(|(id, ..)| id.index());
            requests
        };
        assert_eq!(said(&here), said(&there), "{why}");
        assert!(!said(&here).is_empty(), "{why}");
    }
}

#[test]
fn a_transcript_counts_before_the_old_store() {
    // What the transcript has, whether it is finished, what the app had, and what counts.
    for (output, finished, app, counts) in [
        (500, true, 3, 500),
        (500, true, 900, 500),
        (500, true, 500, 500),
        (500, false, 900, 900),
        (500, false, 3, 500),
        (500, false, 500, 500),
    ] {
        let case = format!("{output} {finished} {app}");
        let told = read(TRANSCRIPT, Some("msg_1"), "req_1", output, finished);
        // Read before the import, and after it.
        let before = Mac::without_transcripts();
        rows(&before, &[("msg_1:req_1", app)]);
        before.keep(vec![told.clone()]);
        before.take_in();
        assert_eq!(counted(&before), (1, counts), "{case}");
        assert!(before.check().holds(), "{case}");
        let after = Mac::without_transcripts();
        rows(&after, &[("msg_1:req_1", app)]);
        after.take_in();
        after.keep(vec![told]);
        assert_eq!(counted(&after), (1, counts), "{case}");
        assert!(after.check().holds(), "{case}");
    }
}

/// A session that was forked begins with copies of what was said before, and some of those say
/// that they are finished and that nothing was used. The app had read the answer itself.
#[test]
fn a_copy_of_zeros_in_a_transcript_does_not_stand_for_the_app_s_row() {
    let zeros = |finished| {
        let mut zeros = read(TRANSCRIPT, Some("msg_1"), "req_1", 0, finished);
        if let Fact::Request(request) = &mut zeros {
            request.tokens.input = Some(0);
        }
        zeros
    };
    for finished in [true, false] {
        for is_before in [true, false] {
            let case = format!("{finished} {is_before}");
            let mac = Mac::without_transcripts();
            rows(&mac, &[("msg_1:req_1", 900)]);
            if is_before {
                mac.keep(vec![zeros(finished)]);
            }
            let taken = mac.take_in();
            assert_eq!((taken.known, taken.requests.added), (0, 1), "{case}");
            mac.keep(vec![zeros(finished)]);
            assert_eq!(counted(&mac), (1, 900), "{case}");
            let check = mac.check();
            assert!(check.holds(), "{case}: {check:#?}");
            assert_eq!(check.requests.same(), 1, "{case}");
        }
        // Where the app had nothing but zeros either, the transcript has said it.
        let mac = Mac::without_transcripts();
        rows(&mac, &[("msg_1:req_1", 0)]);
        mac.change("UPDATE ZTOKENSAMPLE SET ZINPUTTOKENS = 0");
        mac.keep(vec![zeros(finished)]);
        let taken = mac.take_in();
        assert_eq!((taken.known, taken.requests.added), (1, 0));
        assert!(mac.check().holds());
    }
}

/// Of the old store nothing is ever finished, so a push would find every message of a request
/// open. It knows of no messages, and has all of the request or less.
#[test]
fn telemetry_counts_for_a_whole_request_or_not_at_all() {
    let messages = [("msg_1:req_1", 100), ("msg_2:req_1", 200)];
    // What it says was written, and what counts of both together.
    for (output, counts) in [
        (7, (2, 300)),
        (200, (2, 300)),
        (300, (2, 300)),
        (350, (2, 350)),
    ] {
        let telemetry = read("telemetry", None, "req_1", output, true);
        for is_before in [true, false] {
            let mac = Mac::without_transcripts();
            rows(&mac, &messages);
            if is_before {
                mac.keep(vec![telemetry.clone()]);
            }
            mac.take_in();
            mac.keep(vec![telemetry.clone()]);
            assert_eq!(counted(&mac), counts, "{output} {is_before}");
            let check = mac.check();
            assert!(check.holds(), "{output} {is_before}: {check:#?}");
        }
    }
}

#[test]
fn two_messages_of_one_request_stay_two() {
    let messages = [("msg_1:req_1", 100), ("msg_2:req_1", 200)];
    let transcript = read(TRANSCRIPT, Some("msg_2"), "req_1", 200, true);
    // Telemetry knows the request and not the message. It has seen one of the two.
    for telemetry in [100, 200, 7] {
        let telemetry = read("telemetry", None, "req_1", telemetry, true);
        let beside = [
            vec![],
            vec![transcript.clone()],
            vec![transcript.clone(), telemetry],
        ];
        for (case, others) in beside.into_iter().enumerate() {
            let mac = Mac::without_transcripts();
            rows(&mac, &messages);
            mac.keep(others.clone());
            mac.take_in();
            assert_eq!(counted(&mac), (2, 300), "{case} before");
            assert!(mac.check().holds(), "{case}");
            let mac = Mac::without_transcripts();
            rows(&mac, &messages);
            mac.take_in();
            mac.keep(others);
            assert_eq!(counted(&mac), (2, 300), "{case} after");
            assert!(mac.check().holds(), "{case}");
        }
    }
}

#[test]
fn telemetry_that_knows_the_end_is_no_mistake_of_the_import() {
    let mac = Mac::without_transcripts();
    rows(&mac, &[("msg_1:req_1", 100)]);
    mac.take_in();
    mac.keep(vec![read("telemetry", None, "req_1", 200, true)]);
    assert_eq!(counted(&mac), (1, 200));
    let check = mac.check();
    assert!(check.holds(), "{check:#?}");
    assert_eq!((check.requests.otherwise, check.requests.same()), (1, 0));
}
