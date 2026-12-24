//! `/v1/tokens`: the tokens that limits are asked for with. The daemon only answers: who
//! keeps them is a [`TokenDesk`] that the program sets once ([`Hub::tokens_with`]).
//!
//! A token comes in, and never goes out: every answer names one by its fingerprint.

use pacer_api::{Moment, SCHEMA_VERSION, TOKENS, TokenAdded, TokenRemoved, Tokens};
use pacer_ports::Secret;
use serde::Deserialize;
use zeroize::Zeroize;

use crate::http::{self, Line, Request};
use crate::hub::Hub;
use crate::routes::Reply;

/// Where one of them is taken away.
pub const ONE: &str = "/v1/tokens/";

/// Far more than a token and the JSON around it.
const LONGEST: usize = 16 * 1024;

/// Who keeps them, and asks with them.
pub trait TokenDesk: Send + Sync {
    /// As they stood at the last look at them.
    fn list(&self) -> Tokens;
    /// Asks the server once with it, and keeps it if it answered for an account.
    fn add(&self, token: Secret) -> Result<(TokenAdded, u16), Refusal>;
    /// Takes away the one whose fingerprint begins so.
    fn remove(&self, fingerprint: &str) -> Result<(TokenRemoved, u16), Refusal>;
}

/// Why it was not done, in a sentence for whoever asked, with the status of the answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub status: u16,
    pub text: String,
}

impl Refusal {
    pub fn new(status: u16, text: impl Into<String>) -> Self {
        Self {
            status,
            text: text.into(),
        }
    }
}

/// Answers at [`TOKENS`] and below it. Whoever adds or takes away came through the socket.
pub fn answer(line: &mut dyn Line, hub: &Hub, request: &mut Request, path: &str) -> Reply {
    let method = request.method.clone();
    let Some(desk) = hub.desk() else {
        return match (method.as_str(), path == TOKENS) {
            ("GET", true) => Reply::json(&Tokens {
                schema_version: SCHEMA_VERSION,
                generated_at: Moment(hub.clock().now()),
                can_add: false,
                tokens: vec![],
            }),
            _ => Reply::text(409, "This daemon asks with no tokens\n"),
        };
    };
    let done = match (method.as_str(), path.strip_prefix(ONE)) {
        ("GET", None) => return Reply::json(&desk.list()),
        ("POST", None) => sent(line, hub, request).and_then(|token| {
            desk.add(token)
                .map(|(added, status)| (Reply::json(&added), status))
        }),
        ("DELETE", Some(fingerprint)) => desk
            .remove(fingerprint)
            .map(|(removed, status)| (Reply::json(&removed), status)),
        (_, None) => return not_allowed("GET, POST"),
        (_, Some(_)) => return not_allowed("DELETE"),
    };
    match done {
        Ok((reply, status)) => Reply { status, ..reply },
        Err(refusal) => Reply::text(refusal.status, refusal.text + "\n"),
    }
}

fn not_allowed(methods: &'static str) -> Reply {
    let allow: &'static [(&'static str, &'static str)] = match methods {
        "DELETE" => &[("Allow", "DELETE")],
        _ => &[("Allow", "GET, POST")],
    };
    Reply {
        headers: allow,
        ..Reply::text(405, "Method Not Allowed\n")
    }
}

/// The token in the body. What is wrong with that is said without any of it.
fn sent(line: &mut dyn Line, hub: &Hub, request: &mut Request) -> Result<Secret, Refusal> {
    let refused = |why: http::Refused| {
        let reply = why.reply().unwrap_or_else(Reply::not_yet);
        Refusal::new(reply.status, reply.body.trim_end())
    };
    let length = request.length(LONGEST).map_err(refused)?;
    let mut body = http::body(line, hub.clock(), request, length).map_err(refused)?;
    let sent = serde_json::from_slice::<Sent>(&body).ok();
    // Of what is ours to wipe: not the copies that reading it made on the way.
    body.zeroize();
    let token = sent.map(|sent| Secret::new(sent.token));
    token.ok_or_else(|| Refusal::new(400, format!("POST {TOKENS} takes {{\"token\": \"…\"}}")))
}

/// What comes to be added. The token goes into a [`Secret`] as it was read, and nowhere else.
#[derive(Deserialize)]
struct Sent {
    token: String,
}
