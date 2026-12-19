//! An agent's answer, for the tests of this crate.

use pacer_domain::{
    Extras, ModelId, ProviderId, Request, RequestId, SessionId, SourceId, TRANSCRIPT, Tokens,
    UtcMs, WriterId,
};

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
