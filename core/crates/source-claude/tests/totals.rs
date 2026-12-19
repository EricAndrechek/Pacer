//! Small transcripts whose totals were worked out by hand. The same ones as in
//! the Swift app's `JSONLScannerFixtureTests`, which is where the rules come from.

mod common;

use common::{Machine, answer, sum};
use pacer_domain::{Fact, Request, RequestId, UtcMs};

const OPUS: &str = "claude-opus-4-20250514";
const SONNET: &str = "claude-sonnet-4-20250514";

fn line(time: &str, id: &str, model: &str, usage: &str) -> String {
    format!(
        r#"{{"type":"assistant","timestamp":"{time}","requestId":"req{id}","cwd":"/work/acme","message":{{"id":"msg{id}","model":"{model}","usage":{{{usage}}}}}}}"#
    ) + "\n"
}

fn usage([input, output, read, five_minutes, hour]: [u64; 5]) -> String {
    format!(
        r#""input_tokens":{input},"output_tokens":{output},"cache_read_input_tokens":{read},"cache_creation":{{"ephemeral_5m_input_tokens":{five_minutes},"ephemeral_1h_input_tokens":{hour}}}"#
    )
}

/// Two days and two models; an old line with one number for cache writes; two
/// lines that are no requests; and a second session that repeats a request.
fn two_sessions() -> Machine {
    let machine = Machine::new();
    let first = line(
        "2026-03-01T12:00:00.000Z",
        "1",
        OPUS,
        &usage([100, 200, 1000, 50, 10]),
    );
    let old = r#""input_tokens":5,"output_tokens":7,"cache_read_input_tokens":3,"cache_creation_input_tokens":40"#;
    let made_up = usage([9999, 9999, 0, 0, 0]);
    machine.write(
        "acme/s1.jsonl",
        [
            first.as_str(),
            &line("2026-03-01T13:00:00.000Z", "2", OPUS, old),
            &line(
                "2026-03-01T14:00:00.000Z",
                "3",
                SONNET,
                &usage([20, 30, 0, 0, 0]),
            ),
            &line("2026-03-01T15:00:00.000Z", "S", "<synthetic>", &made_up),
            r#"{"type":"user","timestamp":"2026-03-01T16:00:00.000Z","message":{"role":"user"}}"#,
            "\n",
        ]
        .concat(),
    );
    let last = line(
        "2026-03-02T12:00:00.000Z",
        "4",
        OPUS,
        &usage([1, 2, 3, 4, 5]),
    );
    machine.write("acme/s2.jsonl", first + &last);
    machine
}

const SECOND_DAY: UtcMs = UtcMs(1_772_409_600_000);

#[test]
fn every_kind_of_token_adds_up() {
    let machine = two_sessions();
    let (pass, _) = machine.catch_up(None);
    assert_eq!(pass.skipped, 0);

    let requests = machine.requests();
    let of = |model: &str, wanted: &dyn Fn(&&Request) -> bool| {
        let model = |r: &&Request| r.model.as_ref().is_some_and(|m| m.as_str() == model);
        sum(requests.iter().filter(model).filter(wanted))
    };
    // The repeated request once: 100 + 5. The old line's 40 as five minutes.
    assert_eq!(of(OPUS, &|r| r.at < SECOND_DAY), [105, 207, 1003, 90, 10]);
    assert_eq!(of(SONNET, &|_| true), [20, 30, 0, 0, 0]);
    assert_eq!(of(OPUS, &|r| r.at >= SECOND_DAY), [1, 2, 3, 4, 5]);
    assert_eq!(requests.len(), 4);
}

#[test]
fn a_streamed_answer_is_its_finished_copy_whatever_came_first() {
    let copies = [
        answer("r1", "10:00:00.000", 1, false),
        answer("r1", "10:00:02.000", 1, false),
        answer("r1", "10:00:03.000", 289, true),
    ];
    let orders = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    for order in orders {
        // In one file at once, in one file line by line, and in one file each.
        let (whole, grown, apart) = (Machine::new(), Machine::new(), Machine::new());
        whole.write("acme/s1.jsonl", order.map(|n| copies[n].as_str()).concat());
        whole.catch_up(None);
        for n in order {
            grown.append("acme/s1.jsonl", &copies[n]);
            grown.catch_up(None);
            apart.write(&format!("acme/s{n}.jsonl"), &copies[n]);
            apart.catch_up(None);
        }
        for machine in [whole, grown, apart] {
            let requests = machine.requests();
            assert_eq!(requests.len(), 1);
            let kept = &requests[0];
            assert!(kept.finished);
            assert_eq!(kept.tokens.output, Some(289));
            // Its own time, not that of the first copy.
            assert_eq!(kept.at, UtcMs(1_772_359_203_000));
            assert_eq!(kept.id, RequestId::new("r1", Some("m-r1".into())));
        }
    }
}

#[test]
fn thinking_is_that_of_the_finished_copy_and_no_tokens_of_its_own() {
    let line = |id: &str, output: u64, stop: &str, details: &str| {
        format!(
            r#"{{"type":"assistant","timestamp":"2026-03-01T12:00:00.000Z","requestId":"{id}","message":{{"id":"m-{id}","model":"{OPUS}","stop_reason":{stop},"usage":{{"input_tokens":10,"output_tokens":{output}{details}}}}}}}"#
        ) + "\n"
    };
    let machine = Machine::new();
    let thinking = |n: u64| format!(r#","output_tokens_details":{{"thinking_tokens":{n}}}"#);
    machine.write(
        "acme/s1.jsonl",
        [
            line("a", 1, "null", ""),
            line("a", 100, r#""end_turn""#, &thinking(70)),
            line("b", 20, r#""end_turn""#, &thinking(0)),
            line("c", 30, r#""end_turn""#, ""),
        ]
        .concat(),
    );
    machine.catch_up(None);
    let requests = machine.requests();
    let thought: Vec<_> = requests.iter().map(|r| r.tokens.thinking).collect();
    assert_eq!(thought, [Some(70), Some(0), None]);
    assert_eq!(sum(&requests), [30, 150, 0, 0, 0]);
}

/// Claude Code 2.1.330. Its transcripts also hold running totals, a log of
/// requests, recaps and compactions, none of which is a request of its own.
#[test]
fn only_answers_count_in_a_transcript_of_today() {
    let line = |time: &str, id: &str, model: &str, stop: &str, u: [u64; 5]| {
        let [input, output, read, five_minutes, hour] = u;
        let (thinking, written) = (output / 10, five_minutes + hour);
        let counts = format!(
            r#""input_tokens":{input},"output_tokens":{output},"cache_read_input_tokens":{read},"cache_creation_input_tokens":{written},"cache_creation":{{"ephemeral_5m_input_tokens":{five_minutes},"ephemeral_1h_input_tokens":{hour}}}"#
        );
        format!(
            r#"{{"type":"assistant","timestamp":"2026-11-20T{time}.000Z","requestId":"r-{id}","sessionId":"s1","isSidechain":false,"cwd":"/work/acme","version":"2.1.330","message":{{"id":"m-{id}","model":"{model}","role":"assistant","stop_reason":{stop},"usage":{{{counts},"output_tokens_details":{{"thinking_tokens":{thinking}}},"server_tool_use":{{"web_search_requests":0,"web_fetch_requests":0}},"service_tier":"standard","inference_geo":"global","iterations":[{{{counts},"type":"message"}}],"speed":"standard","fallback_credit":null}}}}}}"#
        ) + "\n"
    };
    let (large, small) = ("claude-opus-5-5", "claude-sonnet-5-5");
    let partial = [2, 1, 27_150, 0, 38_067];
    let machine = Machine::new();
    machine.write(
        "acme/s1.jsonl",
        [
            r#"{"type":"api-request","sessionId":"s1","id":"q-1","timestamp":"2026-11-20T10:00:00.000Z","version":"2.1.330","params":{"model":"claude-opus-5-5","max_tokens":128000}}"#,
            "\n",
            r#"{"type":"api-request-blob","sessionId":"s1","hash":"h1","message":{"role":"user","content":[{"type":"text","text":"hello"}]}}"#,
            "\n",
            &line("10:00:01", "A", large, "null", partial),
            &line("10:00:02", "A", large, "null", partial),
            &line("10:00:04", "A", large, r#""tool_use""#, [2, 200, 27_150, 0, 38_067]),
            &line("10:01:00", "B", large, r#""end_turn""#, [1, 450, 65_217, 0, 900]),
            r#"{"type":"system","subtype":"away_summary","timestamp":"2026-11-20T10:05:00.000Z","content":"Recap."}"#,
            "\n",
            r#"{"type":"system","subtype":"compact_boundary","timestamp":"2026-11-20T10:06:00.000Z","content":"Conversation compacted","compactMetadata":{"trigger":"auto","preTokens":204577}}"#,
            "\n",
            r#"{"type":"user","isCompactSummary":true,"timestamp":"2026-11-20T10:06:00.000Z","sessionId":"s1","message":{"role":"user","content":"Summary."}}"#,
            "\n",
            r#"{"type":"cost-state","sessionId":"s1","totalCostUSD":6.97,"modelUsage":{"claude-opus-5-5":{"inputTokens":5632,"outputTokens":32851,"costUSD":6.96},"claude-haiku-5-5":{"inputTokens":10448,"outputTokens":2557,"costUSD":0.002}}}"#,
            "\n",
        ]
        .concat(),
    );
    machine.write(
        "acme/s1/subagents/agent-a1.jsonl",
        line(
            "10:02:00",
            "C",
            small,
            r#""end_turn""#,
            [3, 120, 5_000, 700, 0],
        ),
    );
    let (pass, _) = machine.catch_up(None);
    assert_eq!(pass.skipped, 0);
    assert!(pass.uncounted.is_empty());

    assert_eq!(machine.ids(), ["r-A", "r-B", "r-C"]);
    let requests = machine.requests();
    assert!(requests.iter().all(|request| request.finished));
    assert_eq!(sum(&requests[..2]), [3, 650, 92_367, 0, 38_967]);
    assert_eq!(sum(&requests[2..]), [3, 120, 5_000, 700, 0]);
}

/// Each says what came to be since the start, so the last one is all of it.
#[test]
fn of_what_a_session_says_it_cost_the_last_is_kept() {
    let machine = Machine::new();
    let state = |start: u64, output: u64| {
        format!(
            r#"{{"type":"cost-state","sessionId":"s1","startTime":{start},"modelUsage":{{"model-a":{{"outputTokens":{output},"costUSD":0.5}}}}}}"#
        ) + "\n"
    };
    machine.write(
        "acme/s1.jsonl",
        answer("r1", "10:00:00.000", 1, true) + &state(1_772_358_000_000, 50),
    );
    machine.catch_up(None);
    machine.append(
        "acme/s1.jsonl",
        answer("r2", "10:05:00.000", 1, true)
            + &state(1_772_358_000_000, 60)
            + &state(1_772_359_000_000, 7),
    );
    machine.catch_up(None);
    let totals: Vec<_> = machine
        .facts()
        .into_iter()
        .filter_map(|(_, fact)| match fact {
            Fact::Total(total) => Some((total.tokens.output, total.counted)),
            _ => None,
        })
        .collect();
    assert_eq!(totals, [(Some(60), false), (Some(7), false)]);
    assert_eq!(machine.ids(), ["r1", "r2"]);
}
