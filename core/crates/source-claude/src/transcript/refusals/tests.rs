use pacer_domain::{ErrorKind, UtcMs};
use serde_json::json;

use super::super::files::Part;
use super::super::testing::{errors, read, requests};
use super::*;

fn note(more: &str, text: &str) -> String {
    format!(
        r#"{{"type":"assistant","timestamp":"2026-05-06T20:00:00.123Z","sessionId":"s1","requestId":"r1","isApiErrorMessage":true,{more}"message":{{"id":"u1","model":"<synthetic>","stop_reason":"stop_sequence","content":[{{"type":"text","text":"{text}"}}],"usage":{{"input_tokens":0,"output_tokens":0}}}}}}"#
    )
}

fn only(line: &str) -> ProviderError {
    let (facts, pass) = read(&Part::Subagent, &[line]);
    assert!(requests(&facts).is_empty());
    assert_eq!(pass.skipped, 0);
    let errors = errors(&facts);
    assert_eq!(errors.len(), 1, "{line}");
    errors[0].clone()
}

#[test]
fn a_used_up_limit_says_which_and_until_when() {
    let error = only(&note(
        r#""error":"rate_limit","apiError":"usage_limit_reached","apiErrorStatus":429,"quotaLimits":{"status":"rejected","rateLimitType":"five_hour","resetsAt":1778100000,"overageStatus":"rejected","overageDisabledReason":"org_level_disabled"},"#,
        "You've hit your limit · resets 6pm",
    ));
    assert_eq!(error.kind, ErrorKind::LimitReached);
    assert_eq!(error.at, UtcMs(1_778_097_600_123));
    assert_eq!(error.status, Some(429));
    assert_eq!(error.window, Some(WindowId::new("five_hour")));
    assert_eq!(error.session, Some(SessionId::new("s1")));
    assert_eq!(error.request.as_deref(), Some("r1"));
    assert_eq!(error.model, None);
    let kept = serde_json::to_value(&error.extras).unwrap();
    assert_eq!(
        kept,
        json!({
            "claude-code.api_error": "usage_limit_reached",
            "claude-code.error": "rate_limit",
            "claude-code.overage_disabled_reason": "org_level_disabled",
            "claude-code.overage_status": "rejected",
            "claude-code.quota_status": "rejected",
            "claude-code.resets_at": 1_778_100_000,
        })
    );
    // The words shown to the person are read and not kept.
    assert!(!serde_json::to_string(&error).unwrap().contains("hit your"));
}

#[test]
fn each_error_has_its_kind() {
    use ErrorKind::*;
    let limit = "You've hit your weekly limit · resets Monday";
    let api = "API Error: Server is temporarily limiting requests";
    for (more, text, kind) in [
        (r#""error":"rate_limit","#, limit, LimitReached),
        (r#""error":"rate_limit","#, api, TooFast),
        (
            r#""error":"rate_limit","quotaLimits":{"status":"rejected"},"#,
            api,
            LimitReached,
        ),
        (
            r#""error":"rate_limit","apiError":"model_requires_usage_credits","#,
            limit,
            Failed,
        ),
        (
            r#""error":"authentication_failed","apiErrorStatus":401,"#,
            api,
            Login,
        ),
        (
            r#""error":"server_error","apiErrorStatus":529,"#,
            api,
            Overloaded,
        ),
        (
            r#""error":"server_error","apiErrorStatus":500,"#,
            api,
            Failed,
        ),
        (r#""error":"invalid_request","#, api, Failed),
        (r#""apiErrorStatus":429,"#, api, TooFast),
        ("", api, Failed),
        (r#""error":{"x":1},"quotaLimits":"none","#, "", Failed),
    ] {
        assert_eq!(only(&note(more, text)).kind, kind, "{more}");
    }
}

#[test]
fn a_request_that_is_tried_again_is_an_error_each_time() {
    let line = r#"{"type":"system","subtype":"api_error","level":"error","error":{"status":529,"requestId":"r7"},"retryInMs":500,"retryAttempt":2,"maxRetries":10,"timestamp":"2026-05-06T20:00:00.123Z","sessionId":"s1"}"#;
    let error = only(line);
    assert_eq!(error.kind, ErrorKind::Overloaded);
    assert_eq!(error.status, Some(529));
    assert_eq!(error.request.as_deref(), Some("r7"));
    assert_eq!(
        error.extras.get(&provider(), "retry_attempt"),
        Some(&json!(2))
    );
    // No answer at all: the connection failed.
    let failed = line.replace(r#"{"status":529,"requestId":"r7"}"#, r#"{"cause":{}}"#);
    let error = only(&failed);
    assert_eq!((error.kind, error.status), (ErrorKind::Failed, None));
}

#[test]
fn an_error_on_a_line_that_used_something_is_a_request_too() {
    let line = note(r#""error":"server_error","#, "API Error")
        .replace("<synthetic>", "model-a")
        .replace(r#""output_tokens":0"#, r#""output_tokens":7"#);
    let (facts, _) = read(&Part::Session, &[&line]);
    assert_eq!(errors(&facts)[0].model, Some(ModelId::new("model-a")));
    assert_eq!(requests(&facts)[0].tokens.output, Some(7));
}
