//! What an agent tells, for the tests of this crate.

use pacer_api::{WindowName, WindowNames};
use pacer_domain::{
    Extras, Fact, ModelId, ProviderId, Request, RequestId, SessionId, SourceId, TRANSCRIPT, Tokens,
    UtcMs, WriterId,
};
use serde_json::json;

/// Of five tokens.
pub fn request(writer: &WriterId, id: &str, at: i64, folder: Option<&str>) -> Request {
    Request {
        provider: ProviderId::new("agent-a"),
        writer: writer.clone(),
        other_writers: vec![],
        source: SourceId::new(TRANSCRIPT),
        reader: 1,
        at: UtcMs(at),
        id: RequestId::new(id, None),
        session: Some(SessionId::new("s1")),
        other_sessions: vec![],
        turn: None,
        model: Some(ModelId::new("model-a")),
        folder: folder.map(str::to_owned),
        other_folders: vec![],
        login: None,
        client: None,
        finished: true,
        tokens: Tokens {
            output: Some(5),
            ..Tokens::default()
        },
        speed: None,
        region: None,
        cost: None,
        extras: Extras::default(),
    }
}

/// From `at` on, the session is on that account.
pub fn link(session: &str, account: &str, at: i64) -> Fact {
    let link = json!({ "provider": "agent-a", "writer": "w1", "at": at,
        "account": format!("maker/{account}"), "session": session, "evidence": "response" });
    Fact::Account(serde_json::from_value(link).unwrap())
}

/// How much of the week was used, which ends then.
pub fn reading(account: &str, at: i64, percent: u32, ends: i64) -> Fact {
    let reading = json!({ "provider": "agent-a", "writer": "w1", "at": at, "source": "plugin",
        "account": format!("maker/{account}"), "window": "week", "window_kind": "fixed",
        "length_ms": 7 * 24 * 60 * 60 * 1000, "scope": "account",
        "fraction": f64::from(percent) / 100.0, "resets": ends });
    Fact::Limit(serde_json::from_value(reading).unwrap())
}

pub fn names() -> WindowNames {
    WindowNames::new([WindowName {
        window: "week",
        field: "week",
        label: "Week",
        group: "weekly",
    }])
}
