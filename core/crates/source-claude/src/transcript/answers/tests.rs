use pacer_domain::Fact;
use serde_json::json;

use super::super::testing::{Beside, read, requests};
use super::*;

/// The one request of one line.
fn only(line: &str) -> Request {
    let (facts, _) = read(&Part::Subagent, &[line]);
    let requests = requests(&facts);
    assert_eq!(requests.len(), 1, "{line}");
    requests[0].clone()
}

fn beside(line: &str) -> Beside {
    let (facts, beside) = read(&Part::Subagent, &[line]);
    assert!(facts.is_empty(), "{line}");
    beside
}

/// A finished answer with this in its usage.
fn using(usage: &str) -> String {
    format!(
        r#"{{"type":"assistant","timestamp":"2026-05-06T20:00:00.123Z","sessionId":"s1","version":"2.1.132","cwd":"/work/acme","requestId":"r1","message":{{"id":"m1","model":"model-a","stop_reason":"end_turn","usage":{{{usage}}}}}}}"#
    )
}

#[test]
fn a_line_becomes_a_request() {
    let request = only(&using(
        r#""input_tokens":100,"output_tokens":50,"cache_read_input_tokens":1000,"cache_creation":{"ephemeral_5m_input_tokens":200,"ephemeral_1h_input_tokens":300},"output_tokens_details":{"thinking_tokens":32},"speed":"fast","inference_geo":"us""#,
    ));
    assert_eq!(request.id, RequestId::new("r1", Some("m1".into())));
    assert_eq!(request.at, UtcMs(1_778_097_600_123));
    assert_eq!(request.session, Some(SessionId::new("s1")));
    assert_eq!(request.model, Some(ModelId::new("model-a")));
    assert_eq!(request.client.as_deref(), Some("2.1.132"));
    assert_eq!(request.folder.as_deref(), Some("/work/acme"));
    assert_eq!(request.speed.as_deref(), Some("fast"));
    assert_eq!(request.region.as_deref(), Some("us"));
    assert!(request.finished);
    assert_eq!(
        request.tokens,
        Tokens {
            input: Some(100),
            output: Some(50),
            cache_read: Some(1000),
            cache_write_5m: Some(200),
            cache_write_1h: Some(300),
            input_mixed: None,
            thinking: Some(32),
        }
    );
}

#[test]
fn what_is_not_said_is_unknown_and_not_zero() {
    let tokens = only(&using(r#""output_tokens":0"#)).tokens;
    let expected = Tokens {
        output: Some(0),
        ..Tokens::default()
    };
    assert_eq!(tokens, expected);
}

#[test]
fn one_number_for_cache_writes_counts_as_five_minutes() {
    let written = |usage: &str| {
        let tokens = only(&using(usage)).tokens;
        (tokens.cache_write_5m, tokens.cache_write_1h)
    };
    assert_eq!(
        written(r#""cache_creation_input_tokens":777"#),
        (Some(777), None)
    );
    // The split says nothing although something was written.
    assert_eq!(
        written(
            r#""cache_creation_input_tokens":777,"cache_creation":{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":0}"#
        ),
        (Some(777), Some(0))
    );
    // The split is there and is believed.
    assert_eq!(
        written(
            r#""cache_creation_input_tokens":777,"cache_creation":{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":700}"#
        ),
        (Some(0), Some(700))
    );
}

#[test]
fn an_odd_thinking_count_costs_only_itself() {
    for (details, thinking) in [
        (r#""x""#, None),
        (r#"{"thinking_tokens":"many"}"#, None),
        ("null", None),
        ("{}", None),
        (r#"{"thinking_tokens":0}"#, Some(0)),
    ] {
        let usage = format!(r#""output_tokens":50,"output_tokens_details":{details}"#);
        let tokens = only(&using(&usage)).tokens;
        assert_eq!((tokens.output, tokens.thinking), (Some(50), thinking));
    }
}

/// What was used of that kind is then unknown. Zero would be wrong, and so would be to
/// lose the rest of the request. What was there is kept, for a Pacer that can read it.
#[test]
fn a_count_in_another_form_is_unknown_and_kept_as_it_was() {
    let usage = |kind: &str| {
        let value = |name| {
            if name == kind {
                r#"{"text":7,"words":"not this"}"#
            } else {
                "5"
            }
        };
        let kinds = [
            "input_tokens",
            "output_tokens",
            "cache_read_input_tokens",
            "cache_creation_input_tokens",
        ];
        let kinds = kinds.map(|name| format!(r#""{name}":{}"#, value(name)));
        let (five, hour) = (
            value("ephemeral_5m_input_tokens"),
            value("ephemeral_1h_input_tokens"),
        );
        kinds.join(",")
            + &format!(
                r#","cache_creation":{{"ephemeral_5m_input_tokens":{five},"ephemeral_1h_input_tokens":{hour}}}"#
            )
    };
    let all = only(&using(&usage("none"))).tokens;
    assert_eq!((all.input, all.cache_write_5m), (Some(5), Some(5)));
    for (kind, unknown) in [
        (
            "input_tokens",
            Tokens {
                input: None,
                ..all.clone()
            },
        ),
        (
            "output_tokens",
            Tokens {
                output: None,
                ..all.clone()
            },
        ),
        (
            "cache_read_input_tokens",
            Tokens {
                cache_read: None,
                ..all.clone()
            },
        ),
        ("cache_creation_input_tokens", all.clone()),
        (
            "cache_creation.ephemeral_5m_input_tokens",
            Tokens {
                cache_write_5m: None,
                ..all.clone()
            },
        ),
        (
            "cache_creation.ephemeral_1h_input_tokens",
            Tokens {
                cache_write_1h: None,
                ..all.clone()
            },
        ),
    ] {
        let line = using(&usage(kind.rsplit('.').next().unwrap()));
        let (facts, beside) = read(&Part::Subagent, &[&line]);
        let request = requests(&facts)[0];
        assert_eq!(request.tokens, unknown, "{kind}");
        let kept = request.extras.get(&provider(), "usage").unwrap();
        let field = kept.pointer(&format!("/{}", kind.replace('.', "/")));
        assert_eq!(field, Some(&json!({"text": 7})), "{kind}");
        assert_eq!(beside.uncounted, [format!("usage.{kind}")].into());
        assert_eq!((beside.broken, beside.unknown), (0, 0));
    }
}

/// With the two kinds of cache write unreadable, their sum does not say which it was.
#[test]
fn a_cache_write_of_an_unknown_kind_is_no_five_minute_one() {
    for kinds in ["5", r#"{"ephemeral_1h_input_tokens":"30"}"#] {
        let usage = format!(r#""cache_creation_input_tokens":30,"cache_creation":{kinds}"#);
        let tokens = only(&using(&usage)).tokens;
        assert_eq!((tokens.cache_write_5m, tokens.cache_write_1h), (None, None));
    }
}

#[test]
fn a_request_is_one_even_when_nothing_says_what_it_used() {
    let line = using("").replace(r#""usage":{}"#, r#""usage":[7]"#);
    for (line, kept) in [
        (line.clone(), Some(json!([7]))),
        (line.replace(r#","usage":[7]"#, ""), Some(json!(null))),
        (
            line.replace(r#""usage":[7]"#, r#""usage":"words, perhaps""#),
            None,
        ),
    ] {
        let (facts, beside) = read(&Part::Subagent, &[&line]);
        let request = requests(&facts)[0];
        assert_eq!(request.tokens, Tokens::default());
        assert_eq!(request.extras.get(&provider(), "usage"), kept.as_ref());
        assert_eq!((beside.unknown, beside.uncounted.len()), (1, 0));
    }
    let line = using(r#""output_tokens":5"#).replace(r#""model":"model-a","#, "");
    assert_eq!(only(&line).model, None);
    assert_eq!(only(&line).tokens.output, Some(5));
}

/// A new kind of token is billed. This version cannot count it, and says so.
#[test]
fn a_number_pacer_does_not_know_is_kept_under_its_name() {
    let call = r#"{"input_tokens":3,"output_tokens":50,"audio_input_tokens":777}"#;
    let line = using(&format!(
        r#""input_tokens":3,"output_tokens":50,"audio_input_tokens":777,"later":0,"fallback_credit":null,"acme secret":1,"cache_creation":{{"ephemeral_1d_input_tokens":9}},"iterations":[{call}]"#
    ));
    let (facts, beside) = read(&Part::Subagent, &[&line]);
    let request = requests(&facts)[0];
    let kept = |name: &str| request.extras.get(&provider(), name).cloned();
    assert_eq!(kept("usage.audio_input_tokens"), Some(json!(777)));
    assert_eq!(
        kept("usage.cache_creation.ephemeral_1d_input_tokens"),
        Some(json!(9))
    );
    assert_eq!(
        kept("usage.iterations.0.audio_input_tokens"),
        Some(json!(777))
    );
    assert_eq!(kept("usage.later"), Some(json!(0)));
    assert!(!format!("{:?}", request.extras).contains("secret"));
    // What is nothing is nothing that was not counted.
    let names = [
        "usage.(not a plain name)",
        "usage.audio_input_tokens",
        "usage.cache_creation.ephemeral_1d_input_tokens",
    ];
    assert_eq!(beside.uncounted.iter().collect::<Vec<_>>(), names);
    assert_eq!(request.tokens.input, Some(3));
}

#[test]
fn what_claude_code_made_up_is_no_request() {
    let line = using(r#""input_tokens":10,"output_tokens":5"#).replace("model-a", NO_MODEL);
    assert_eq!(beside(&line), Beside::default());
}

#[test]
fn a_line_without_what_a_request_needs_is_of_a_new_kind() {
    let whole = using(r#""input_tokens":1,"output_tokens":1"#);
    for (present, missing) in [
        (r#""timestamp":"2026-05-06T20:00:00.123Z","#, "timestamp"),
        (
            r#","model":"model-a","stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":1}"#,
            "message.usage",
        ),
    ] {
        let beside = beside(&whole.replace(present, ""));
        assert_eq!((beside.broken, beside.unknown), (0, 1));
        assert_eq!(beside.drift, [format!("missing {missing}")].into());
    }
    let no_message = r#"{"type":"assistant","message":"hi"}"#;
    assert_eq!(beside(no_message).unknown, 1);
    // A store would refuse the batch around it.
    let long_ago = whole.replace("2026-05", "1966-05");
    assert_eq!(beside(&long_ago).unknown, 1);
}

/// One of the two is there, so it is a request of which something is missing.
#[test]
fn a_count_by_another_name_is_missed() {
    let uncounted = |usage: &str| {
        let (facts, beside) = read(&Part::Subagent, &[&using(usage)]);
        assert_eq!((requests(&facts).len(), beside.unknown), (1, 0));
        beside.uncounted.into_iter().collect::<Vec<_>>()
    };
    assert_eq!(uncounted(r#""input_tokens":1,"output_tokens":1"#).len(), 0);
    assert_eq!(
        uncounted(r#""input_tokens":1,"written_tokens":1"#),
        ["usage.output_tokens", "usage.written_tokens"]
    );
    assert_eq!(uncounted(r#""output_tokens":1"#), ["usage.input_tokens"]);
    let (_, beside) = read(&Part::Subagent, &[&using(r#""read":1,"written":1"#)]);
    assert_eq!((beside.unknown, beside.uncounted.len()), (1, 0));
}

#[test]
fn a_request_without_an_id_is_known_by_its_message() {
    let line = using(r#""output_tokens":5"#).replace(r#""requestId":"r1","#, r#""uuid":"u1","#);
    let id = |line: &str| only(line).id;
    let anthropics = line.replace(r#""m1""#, r#""msg_01A""#);
    assert_eq!(id(&anthropics), RequestId::known_as("msg_01A"));
    // Wherever it was copied to, and whatever line it is on.
    let copied = anthropics.replace("s1", "s2").replace("u1", "u2");
    assert_eq!(id(&copied), RequestId::known_as("msg_01A"));
    // A gateway may count from 1 again in the next session.
    assert_eq!(id(&line), RequestId::known_as("s1 m1"));
    assert_ne!(id(&line.replace("s1", "s2")), id(&line));

    let no_message = line.replace(r#""id":"m1","#, "");
    assert_eq!(id(&no_message), RequestId::known_as("u1"));
    let no_session = line.replace(r#""sessionId":"s1","#, "");
    assert_eq!(id(&no_session), RequestId::known_as("u1"));
    let nameless = no_message.replace(r#""uuid":"u1","#, "");
    assert_eq!(id(&nameless), id(&nameless));
    assert_ne!(id(&nameless.replace(":5", ":6")), id(&nameless));
}

/// Each of them once, though its last copy has the numbers.
#[test]
fn a_streamed_answer_without_an_id_is_one_request() {
    let line = using(r#""output_tokens":5"#)
        .replace(r#""requestId":"r1","#, "")
        .replace(r#""m1""#, r#""msg_01A""#);
    let partial = line.replace("end_turn", "").replace(":5", ":1");
    let (facts, _) = read(&Part::Subagent, &[&partial, &line]);
    let [partial, whole] = &facts[..] else {
        panic!("{}", facts.len())
    };
    assert_eq!(partial.key(), whole.key());
    assert_eq!(partial.clone().merge(whole.clone()), *whole);
}

#[test]
fn a_request_without_a_message_id_keeps_the_providers() {
    let line = using(r#""output_tokens":5"#).replace(r#""id":"m1","#, "");
    assert_eq!(only(&line).id, RequestId::new("r1", None));
}

/// A forked session begins with a copy of the one it came from, under its own id.
/// The work was done once, and by the first.
#[test]
fn a_copied_line_is_credited_to_the_session_that_made_the_request() {
    let line = using(r#""output_tokens":5"#);
    let from = |more: &str| {
        let request = only(&line.replace(r#""sessionId":"s1""#, more));
        (request.session, request.other_sessions)
    };
    let first = (Some(SessionId::new("s0")), vec![SessionId::new("s1")]);
    assert_eq!(from(r#""sessionId":"s1","requestSessionId":"s0""#), first);
    assert_eq!(
        from(r#""sessionId":"s1","forkedFrom":{"sessionId":"s0","messageUuid":"u"}"#),
        first
    );
    assert_eq!(
        from(r#""sessionId":"s1","forkedFrom":"s0""#),
        (Some(SessionId::new("s1")), vec![])
    );
}

/// A first model that gave up and another that answered. The line's own usage
/// mixes the two.
fn fallback(output: u64, stop_reason: &str) -> String {
    let usage = format!(
        r#""input_tokens":50,"output_tokens":{output},"cache_read_input_tokens":10000,"cache_creation_input_tokens":3000,"cache_creation":{{"ephemeral_5m_input_tokens":27000,"ephemeral_1h_input_tokens":0}},"output_tokens_details":{{"thinking_tokens":7}},"server_tool_use":{{"web_search_requests":2,"web_fetch_requests":0}},"iterations":[{{"type":"message","model":"model-b","input_tokens":40,"output_tokens":4200,"cache_read_input_tokens":0,"cache_creation_input_tokens":27000,"cache_creation":{{"ephemeral_5m_input_tokens":27000,"ephemeral_1h_input_tokens":0}}}},{{"type":"fallback_message","input_tokens":50,"output_tokens":{output},"cache_read_input_tokens":10000,"cache_creation_input_tokens":3000,"cache_creation":{{"ephemeral_5m_input_tokens":3000,"ephemeral_1h_input_tokens":0}}}}]"#
    );
    using(&usage).replace(r#""end_turn""#, stop_reason).replace(
        r#""type":"assistant""#,
        r#""type":"assistant","costUSD":0.25"#,
    )
}

#[test]
fn each_model_call_is_its_own_request() {
    let (facts, _) = read(&Part::Subagent, &[&fallback(900, r#""end_turn""#)]);
    let requests = requests(&facts);
    let [first, last] = requests[..] else {
        panic!("{}", requests.len())
    };
    assert_eq!(first.id, RequestId::new("r1", Some("m1".into())).part(0));
    assert_eq!(first.model, Some(ModelId::new("model-b")));
    assert_eq!(
        first.tokens,
        Tokens {
            input: Some(40),
            output: Some(4200),
            cache_read: Some(0),
            cache_write_5m: Some(27000),
            cache_write_1h: Some(0),
            ..Tokens::default()
        }
    );
    assert_eq!(last.id, RequestId::new("r1", Some("m1".into())));
    // The call does not name a model, so it is the line's.
    assert_eq!(last.model, Some(ModelId::new("model-a")));
    assert_eq!(
        last.tokens,
        Tokens {
            input: Some(50),
            output: Some(900),
            cache_read: Some(10000),
            cache_write_5m: Some(3000),
            cache_write_1h: Some(0),
            thinking: Some(7),
            ..Tokens::default()
        }
    );

    // What is said once for the answer is the last call's alone.
    let says = |request: &Request, name| request.extras.get(&provider(), name).cloned();
    assert_eq!(says(first, "iteration_type"), Some(json!("message")));
    assert_eq!(
        says(last, "iteration_type"),
        Some(json!("fallback_message"))
    );
    assert_eq!(says(first, "web_search_requests"), None);
    assert_eq!(says(last, "web_search_requests"), Some(json!(2)));
    assert_eq!(says(first, "iterations"), Some(json!(2)));
    assert_eq!(first.cost, None);
    assert_eq!(last.cost.as_ref().map(|cost| cost.amount), Some(0.25));
}

#[test]
fn every_call_of_a_streamed_answer_keeps_its_finished_copy() {
    let (partial, finished) = (fallback(1, "null"), fallback(900, r#""end_turn""#));
    let (facts, _) = read(&Part::Subagent, &[&finished, &partial]);
    let merged = |from: usize, to: usize| facts[from].clone().merge(facts[to].clone());
    assert_eq!(merged(0, 2), facts[0]);
    assert_eq!(merged(3, 1), facts[1]);
    let Fact::Request(answer) = &facts[1] else {
        panic!()
    };
    assert_eq!(answer.tokens.output, Some(900));
}

#[test]
fn calls_that_cannot_be_read_leave_the_lines_own_usage() {
    for calls in [
        r#""x""#,
        "[]",
        "[1,2]",
        r#"[{"model":"<synthetic>"},{"model":"<synthetic>"}]"#,
        r#"[{"output_tokens":1}]"#,
    ] {
        let request = only(&using(&format!(
            r#""output_tokens":9,"iterations":{calls}"#
        )));
        assert_eq!(request.tokens.output, Some(9), "{calls}");
        assert_eq!(request.id, RequestId::new("r1", Some("m1".into())));
    }
}

#[test]
fn a_blanked_copy_says_the_same_as_the_line_it_is_a_copy_of() {
    let counts = r#""input_tokens":2,"output_tokens":90,"cache_read_input_tokens":700,"cache_creation_input_tokens":40,"cache_creation":{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":40}"#;
    let blank = r#""input_tokens":0,"output_tokens":0,"cache_read_input_tokens":0,"cache_creation_input_tokens":0,"cache_creation":{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":40}"#;
    let more = r#""output_tokens_details":{"thinking_tokens":7}"#;
    let call = format!(r#""iterations":[{{{counts},"type":"message"}}]"#);
    let original = only(&using(&format!("{counts},{more},{call}")));
    let copied = |from: &str| {
        let line = using(&format!("{blank},{more},{call}"));
        only(&line.replace(r#""sessionId":"s1""#, &format!(r#""sessionId":"s2"{from}"#)))
    };
    let mut marked = copied(r#","requestSessionId":"s1""#);
    assert_eq!(marked.other_sessions, [SessionId::new("s2")]);
    marked.other_sessions.clear();
    assert_eq!(marked, original);
    assert_eq!(original.tokens.output, Some(90));

    // This one does not say that it is a copy, so it must lose to the original.
    let unmarked = copied("");
    assert_eq!(unmarked.tokens.output, Some(0));
    let kept = Fact::from(unmarked).merge(original.clone().into());
    let original = Request {
        other_sessions: vec![SessionId::new("s2")],
        ..original
    };
    assert_eq!(kept, Fact::from(original));
}

/// Every field, as Claude Code writes them.
const EVERYTHING: &str = r#"{"type":"assistant","timestamp":"2026-11-04T14:50:06.469Z","requestId":"r1","sessionId":"s1","cwd":"/work/acme","version":"2.1.316","entrypoint":"cli","isSidechain":true,"agentId":"a01","requestedModel":"model-a","advisorModel":"model-b","effort":"xhigh","perTurnEffort":"high","promptCacheRequested":"1h","sessionKind":"bg","gitBranch":"feat/acme","attributionAgent":"Explore","attributionSkill":"acme-skill","attributionPlugin":"globex","attributionMcpServer":"acme-mcp","attributionMcpTool":"list_things","isApiErrorMessage":false,"message":{"id":"m1","model":"model-a","stop_reason":"tool_use","content":[{"type":"text","text":"SECRET"}],"diagnostics":{"cache_miss_reason":{"type":"tools_changed"}},"usage":{"input_tokens":2,"output_tokens":666,"service_tier":"priority","server_tool_use":{"web_search_requests":3,"web_fetch_requests":1},"iterations":[{"input_tokens":2,"output_tokens":666,"type":"message"}]}}}"#;

#[test]
fn what_else_a_line_says_is_kept_and_what_people_wrote_is_not() {
    let part = Part::Workflow {
        run: "run-1".into(),
    };
    let (facts, beside) = read(&part, &[EVERYTHING]);
    assert_eq!(beside, Beside::default());
    let kept = serde_json::to_value(&requests(&facts)[0].extras).unwrap();
    assert_eq!(
        kept,
        json!({
            "claude-code.advisor_model": "model-b",
            "claude-code.agent_id": "a01",
            "claude-code.attribution_agent": "Explore",
            "claude-code.attribution_mcp_server": "acme-mcp",
            "claude-code.attribution_mcp_tool": "list_things",
            "claude-code.attribution_plugin": "globex",
            "claude-code.attribution_skill": "acme-skill",
            "claude-code.cache_miss_reason": "tools_changed",
            "claude-code.effort": "xhigh",
            "claude-code.entrypoint": "cli",
            "claude-code.file_kind": "workflow",
            "claude-code.git_branch": "feat/acme",
            "claude-code.is_sidechain": true,
            "claude-code.per_turn_effort": "high",
            "claude-code.prompt_cache_requested": "1h",
            "claude-code.requested_model": "model-a",
            "claude-code.service_tier": "priority",
            "claude-code.session_kind": "bg",
            "claude-code.stop_reason": "tool_use",
            "claude-code.web_fetch_requests": 1,
            "claude-code.web_search_requests": 3,
            "claude-code.workflow_run": "run-1",
        })
    );
    assert!(!serde_json::to_string(&facts).unwrap().contains("SECRET"));
}

#[test]
fn what_a_helper_asked_is_told_from_what_the_session_asked() {
    let is_helpers = |part: &Part, line: &str| {
        let (facts, _) = read(part, &[line]);
        let extras = &requests(&facts)[0].extras;
        let has = |(name, value): &Mark| extras.get(&provider(), name) == Some(value);
        helper_marks().iter().any(has)
    };
    let line = &using(r#""output_tokens":9"#);
    let run = "run-1".to_owned();
    assert!(is_helpers(&Part::Subagent, line));
    assert!(is_helpers(&Part::Workflow { run }, line));
    assert!(!is_helpers(&Part::Session, line));
    assert!(!is_helpers(&Part::Unknown, line));
    // Older versions wrote a subagent's lines between those of its session.
    let aside = |is: &str| {
        line.replace(
            r#""sessionId""#,
            &format!(r#""isSidechain":{is},"sessionId""#),
        )
    };
    assert!(is_helpers(&Part::Session, &aside("true")));
    assert!(!is_helpers(&Part::Session, &aside("false")));
}

#[test]
fn an_odd_field_costs_only_itself() {
    let line = r#"{"type":"assistant","timestamp":"2026-05-06T20:00:00.123Z","requestId":"r1","isSidechain":"yes","agentId":7,"effort":["x"],"gitBranch":{"a":1},"costUSD":"1","cwd":5,"message":{"id":"m1","model":"model-a","stop_reason":"end_turn","diagnostics":5,"usage":{"input_tokens":1,"output_tokens":5,"service_tier":3,"speed":7,"server_tool_use":{"web_search_requests":"three","web_fetch_requests":2},"iterations":"several"}}}"#;
    let (facts, _) = read(&Part::Session, &[line]);
    let request = requests(&facts)[0];
    assert_eq!(request.tokens.output, Some(5));
    assert_eq!((&request.folder, &request.speed), (&None, &None));
    assert_eq!(request.cost, None);
    assert_eq!(
        serde_json::to_value(&request.extras).unwrap(),
        json!({
            "claude-code.stop_reason": "end_turn",
            "claude-code.web_fetch_requests": 2,
            "claude-code.usage": {
                "input_tokens": 1, "output_tokens": 5, "service_tier": 3, "speed": 7,
                "server_tool_use": {"web_search_requests": "three", "web_fetch_requests": 2},
                "iterations": "several",
            },
        })
    );
}
