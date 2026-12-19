use pacer_domain::TurnId;
use serde_json::json;

use super::super::testing::{WRITTEN, events, read, requests};
use super::*;

fn answer(second: u32, request: &str) -> String {
    format!(
        r#"{{"type":"assistant","timestamp":"2026-03-01T12:00:{second:02}.000Z","sessionId":"s1","cwd":"/work/acme","version":"2.1.0","entrypoint":"cli","requestId":"{request}","message":{{"id":"m-{request}","model":"model-a","stop_reason":"end_turn","usage":{{"input_tokens":1,"output_tokens":2}}}}}}"#
    )
}

fn prompt(second: u32, id: &str) -> String {
    format!(
        r#"{{"type":"user","timestamp":"2026-03-01T12:00:{second:02}.000Z","sessionId":"s1","cwd":"/work/acme","entrypoint":"cli","promptId":"{id}","message":{{"role":"user","content":"hello"}}}}"#
    )
}

fn title(words: &str) -> String {
    format!(r#"{{"type":"custom-title","customTitle":"{words}","sessionId":"s1"}}"#)
}

fn agent_name(words: &str) -> String {
    format!(r#"{{"type":"agent-name","agentName":"{words}","sessionId":"s1"}}"#)
}

fn made_up(words: &str) -> String {
    format!(r#"{{"type":"ai-title","aiTitle":"{words}","sessionId":"s1"}}"#)
}

const START: i64 = 1_772_366_400_000;

/// The names given, each with the milliseconds since the first line.
fn names(lines: &[String]) -> Vec<(i64, Option<String>)> {
    let lines: Vec<_> = lines.iter().map(String::as_str).collect();
    let (facts, pass) = read(&Part::Session, &lines);
    assert!(pass.is_nothing());
    let events = events(&facts).into_iter();
    let named = events.filter(|event| event.event == SessionEventKind::Named);
    named
        .map(|event| (event.at.0 - START, event.name.clone()))
        .collect()
}

#[test]
fn a_session_begins_where_and_when_its_first_line_was_written() {
    let early =
        r#"{"type":"queue-operation","timestamp":"2026-03-01T11:59:00.000Z","sessionId":"s1"}"#;
    let (facts, _) = read(
        &Part::Session,
        &[
            r#"{"type":"mode","mode":"default"}"#,
            early,
            &prompt(0, "p1"),
            &answer(5, "r1"),
        ],
    );
    let events = events(&facts);
    assert_eq!(events.len(), 1);
    let start = events[0];
    assert_eq!(start.event, SessionEventKind::Started);
    assert_eq!(start.at, UtcMs(START));
    assert_eq!(start.folder.as_deref(), Some("/work/acme"));
    assert_eq!(
        serde_json::to_value(&start.extras).unwrap(),
        json!({"claude-code.entrypoint": "cli"})
    );
    // A subagent's transcript is a part of a session that has begun.
    let (facts, _) = read(&Part::Subagent, &[&prompt(0, "p1"), &title("Acme")]);
    assert!(facts.is_empty());
}

#[test]
fn a_request_belongs_to_the_prompt_before_it() {
    // The result of a tool holds the same words inside a text, and a field of the
    // same name further in.
    let tool = r#"{"type":"user","timestamp":"2026-03-01T12:00:07.000Z","toolUseResult":{"promptId":"other","out":"{\"promptId\":\"p9\"}"},"promptId":"p1"}"#;
    let (facts, _) = read(
        &Part::Subagent,
        &[
            &answer(0, "r0"),
            &prompt(1, "p1"),
            &answer(2, "r1"),
            tool,
            &answer(8, "r2"),
            &prompt(9, "p2"),
            &answer(10, "r3"),
        ],
    );
    let turns: Vec<_> = requests(&facts).iter().map(|r| r.turn.clone()).collect();
    let turn = |id| Some(TurnId::new(id));
    assert_eq!(turns, [None, turn("p1"), turn("p1"), turn("p2")]);
}

#[test]
fn a_name_is_news_once() {
    let repeated = [
        prompt(0, "p1"),
        made_up("Fix the build"),
        answer(5, "r1"),
        made_up("Fix the build"),
        made_up("Fix the build"),
    ];
    assert_eq!(names(&repeated), [(0, Some("Fix the build".into()))]);
}

#[test]
fn a_persons_name_is_kept_over_the_one_made_up() {
    let lines = [
        prompt(0, "p1"),
        made_up("Fix the build"),
        agent_name("builder"),
        answer(5, "r1"),
        title("Acme release"),
        made_up("Fix the build"),
        agent_name("builder"),
        title("Acme release"),
        answer(9, "r2"),
        title("Globex release"),
        made_up("Another"),
    ];
    let name = |at, name: &str| (at, Some(name.to_owned()));
    assert_eq!(
        names(&lines),
        [
            name(0, "Fix the build"),
            // Nothing says that time has passed, and it still comes later.
            name(1, "builder"),
            name(5000, "Acme release"),
            name(9000, "Globex release"),
        ]
    );
}

#[test]
fn a_removed_name_makes_room_for_the_one_made_up() {
    let lines = [
        prompt(0, "p1"),
        title("Acme"),
        title(""),
        title(""),
        made_up("Fix the build"),
        title(""),
        made_up("Fix the build"),
    ];
    assert_eq!(
        names(&lines),
        [
            (0, Some("Acme".into())),
            (1, None),
            (2, Some("Fix the build".into()))
        ]
    );
}

#[test]
fn a_name_from_before_any_time_is_known_waits_for_it() {
    let lines = [
        title("Acme"),
        title("Globex"),
        prompt(3, "p1"),
        title("Globex"),
    ];
    assert_eq!(names(&lines), [(3000, Some("Globex".into()))]);
    // The same words from someone better: no event, and better from then on.
    let lines = [
        prompt(0, "p1"),
        made_up("Acme"),
        title("Acme"),
        made_up("Other"),
    ];
    assert_eq!(names(&lines), [(0, Some("Acme".into()))]);
}

#[test]
fn a_line_that_is_no_json_is_counted_and_passed_over() {
    let (facts, pass) = read(
        &Part::Subagent,
        &[
            "{not json",
            "\0\0\0\0",
            "[1,2]",
            "",
            "   ",
            r#"{"type":"assistant","message":{"id":}"#,
            r#"{"type":"assistant","message":{"id":"m"}}}"#,
            &answer(1, "r1"),
        ],
    );
    assert_eq!(requests(&facts).len(), 1);
    // `[1,2]` is JSON, and nothing in it was used.
    assert_eq!((pass.broken, pass.unknown), (4, 0));
}

/// Claude Code is updated every few days, and any of these could be in the next one.
#[test]
fn an_answer_by_another_name_is_noticed() {
    let line = answer(1, "r1");
    let usage = r#"{"input_tokens":1,"output_tokens":2}"#;
    for new in [
        line.replace(r#""type":"assistant""#, r#""type":"answer""#),
        line.replace(r#""message":"#, r#""reply":"#),
        // All of it in other places.
        format!(r#"{{"type":"answer","model":"model-a","usage":{usage}}}"#),
        format!(r#"{{"type":"answer","requestId":"r1","used":{usage}}}"#),
        format!(r#"["assistant",{usage}]"#),
        // Sound to everyone but us.
        line.replace(r#""type":"#, r#""type":"message","type":"#),
    ] {
        let (facts, pass) = read(&Part::Subagent, &[&new]);
        assert_eq!((facts.len(), pass.broken, pass.unknown), (0, 0, 1), "{new}");
    }
    // What tells of an answer that has a line of its own, or had.
    for other in [
        format!(r#"{{"type":"progress","data":{{"message":{line}}}}}"#),
        format!(r#"{{"type":"user","promptId":"p1","toolUseResult":{{"usage":{usage}}}}}"#),
        r#"{"type":"new","usage":null,"about":"{\"usage\":5}"}"#.to_owned(),
    ] {
        let (_, pass) = read(&Part::Subagent, &[&other]);
        assert!(pass.is_nothing(), "{other}");
    }
}

#[test]
fn what_is_missing_has_the_time_and_the_version_of_its_line() {
    let writer = WriterId::new("w1");
    let secret = "SECRET";
    let gaps = |written: i64, lines: &[String]| {
        let at = UtcMs(START + written);
        let mut reader = Reader::new(
            &writer,
            &Part::Subagent,
            Owners::default(),
            at,
            SoFar::default(),
        );
        lines.iter().for_each(|line| reader.line(line.as_bytes()));
        let gaps = reader.so_far.gaps.of("").gaps;
        assert!(!format!("{gaps:?}").contains(secret));
        let told = gaps.into_iter().map(|gap| {
            let minutes = (gap.at.start().0 - START) / 60_000;
            (minutes, gap.client, gap.lines)
        });
        told.collect::<Vec<_>>()
    };
    const HOUR: i64 = 60 * 60 * 1000;
    let unknown = |time: &str, version: &str| {
        let line = answer(1, "r1").replace(r#""usage""#, r#""used""#);
        let line = line.replace("12:00:01", time);
        line.replace("2.1.0", version)
    };
    let version = |version: &str| Some(version.to_owned());
    let lines = [
        unknown("12:20:00", "2.3.0"),
        unknown("12:29:59", "2.3.0"),
        unknown("12:31:00", &format!("2.3.1-{secret}")),
        unknown("12:32:00", secret),
    ];
    let expected = [
        (15, version("2.3.0"), 2),
        (30, None, 1),
        (30, version("2.3.1"), 1),
    ];
    assert_eq!(gaps(HOUR, &lines), expected);

    // Broken lines do not say. The line before them does, and else the file.
    let broken = format!("{{{secret}");
    assert_eq!(gaps(HOUR, std::slice::from_ref(&broken)), [(60, None, 1)]);
    let after = [answer(0, "r1").replace("12:00", "12:16"), broken];
    assert_eq!(gaps(HOUR, &after), [(15, None, 1)]);
    // Nor does a date that no line of this file can have.
    let wrong = [unknown("12:20:00", "2.3.0").replace("2026", "2099")];
    assert_eq!(gaps(HOUR, &wrong), [(60, version("2.3.0"), 1)]);
}

#[test]
fn odd_encodings_are_read_or_counted() {
    let writer = WriterId::new("w1");
    let mut reader = Reader::new(
        &writer,
        &Part::Subagent,
        Owners::default(),
        WRITTEN,
        SoFar::default(),
    );
    let line = answer(1, "r1");
    reader.line(&[b"\xef\xbb\xbf", line.as_bytes(), b" \r"].concat());
    // Half of an emoji and a broken byte, in text that is passed over.
    let broken = answer(2, "r2").into_bytes();
    let text = [
        br#""content":[{"text":"\ud83d "#.as_slice(),
        b"\xff",
        br#""}],"id":"#,
    ]
    .concat();
    let at = memchr::memmem::find(&broken, br#""id":"#).unwrap();
    reader.line(&[&broken[..at], &text, &broken[at + 5..]].concat());
    // A name with an escape in it, which cannot be borrowed.
    reader.line(answer(3, r"r\u0033").as_bytes());
    let ids: Vec<_> = requests(&reader.facts)
        .iter()
        .map(|request| request.id.request().unwrap().to_owned())
        .collect();
    assert_eq!(ids, ["r1", "r2", "r3"]);
    assert!(reader.so_far.gaps.is_empty());

    let wide: Vec<u8> = line.encode_utf16().flat_map(u16::to_le_bytes).collect();
    reader.line(&wide);
    assert_eq!(reader.facts.len(), 3);
    assert!(!reader.so_far.gaps.is_empty());
}

#[test]
fn a_field_that_is_gone_is_reported() {
    let line = answer(1, "r1")
        .replace(r#""requestId":"r1","#, "")
        .replace(r#""output_tokens":2"#, r#""output":2"#);
    let (_, pass) = read(&Part::Session, &[&line]);
    let expected = ["missing requestId", "missing usage.output_tokens"];
    assert_eq!(pass.drift.iter().collect::<Vec<_>>(), expected);
    let uncounted = ["usage.output", "usage.output_tokens"].map(str::to_owned);
    assert_eq!(pass.uncounted, uncounted.into());
}
