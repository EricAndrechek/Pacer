//! Which question each path is, and how its answer is sent.

use std::collections::HashMap;

use pacer_api::{PROMETHEUS, SETTING, STORE, TOKENS, to_json};
use pacer_ports::{StoreError, StoreResult};
use serde::Serialize;

use crate::answers::{Answers, Compare, Whose};

pub const JSON: &str = "application/json; charset=utf-8";
pub const TEXT: &str = "text/plain";

/// What is answered here. [`crate::server`] has the others.
pub const FROM_THE_STORE: [&str; 18] = [
    "/metrics",
    "/v1/snapshot",
    "/v1/accounts",
    "/v1/session",
    "/v1/sessions",
    "/v1/limits",
    "/v1/limits/history",
    "/v1/limits/cycles",
    "/v1/limits/forecast",
    "/v1/limits/forecast/compare",
    "/v1/usage/daily",
    "/v1/usage/models",
    "/v1/usage/compared",
    "/v1/usage/forecast",
    "/v1/usage/forecast/month",
    "/v1/settings",
    "/v1/projects",
    "/v1/collections",
];

/// What people set up, and what became of it. It says where everything is, so whoever comes
/// from anywhere does not hear of it.
pub fn is_private(path: &str) -> bool {
    let all = [
        "/v1/settings",
        "/v1/projects",
        "/v1/collections",
        STORE,
        TOKENS,
    ];
    all.contains(&path) || path.starts_with(SETTING)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub status: u16,
    pub kind: &'static str,
    /// Beside those every answer has.
    pub headers: &'static [(&'static str, &'static str)],
    pub body: String,
}

impl Reply {
    pub fn text(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            kind: TEXT,
            headers: &[],
            body: body.into(),
        }
    }

    pub fn json(answer: &impl Serialize) -> Self {
        Self {
            status: 200,
            kind: JSON,
            headers: &[],
            body: to_json(answer),
        }
    }

    /// For a question that can be answered later.
    pub fn not_yet() -> Self {
        Self {
            headers: &[("Retry-After", "5")],
            ..Self::text(503, "No data yet\n")
        }
    }

    /// For a change that was not made, and can be tried again.
    pub fn not_now() -> Self {
        Self {
            headers: &[("Retry-After", "5")],
            ..Self::text(
                503,
                "Nothing was changed: the store cannot be written now\n",
            )
        }
    }
}

/// The answer to one of [`FROM_THE_STORE`], asked as `/v1/usage/daily?days=3`.
pub fn reply(answers: &Answers, target: &str) -> StoreResult<Reply> {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    match answer(answers, path, &parameters(query)) {
        Ok(reply) | Err(Refused::Reply(reply)) => Ok(reply),
        Err(Refused::Store(error)) => Err(error),
    }
}

/// Why there is no answer.
#[derive(Debug)]
pub(crate) enum Refused {
    Reply(Reply),
    Store(StoreError),
}

impl Refused {
    /// Of a question that makes no sense, with what would.
    pub fn misasked(why: String) -> Self {
        Self::Reply(Reply::text(400, why))
    }
}

impl From<StoreError> for Refused {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

fn answer(
    answers: &Answers,
    path: &str,
    query: &HashMap<String, String>,
) -> Result<Reply, Refused> {
    let given = |name| query.get(name).map(String::as_str);
    let number = |name| given(name).and_then(|number| number.parse::<i64>().ok());
    let whose = || -> Result<Option<Whose>, Refused> {
        // `config_dir` too names an account, in the app. Nothing tells the core yet
        // whose login is in which folder, and then the app as well answers for all.
        let word = given("account").filter(|word| !word.is_empty());
        let Some(word) = word else {
            return Ok(None);
        };
        let whose = answers.whose(word)?.map_err(Refused::misasked)?;
        Ok(Some(whose))
    };
    Ok(match path {
        "/metrics" => Reply {
            kind: PROMETHEUS,
            ..Reply::text(200, answers.metrics(whose()?.as_ref())?.text())
        },
        "/v1/snapshot" => Reply::json(&answers.snapshot(whose()?.as_ref())?),
        "/v1/accounts" => Reply::json(&answers.accounts()?),
        "/v1/session" => match given("id").filter(|id| !id.trim().is_empty()) {
            None => Reply::text(
                400,
                "Pass ?id=<session id> (Claude Code sets CLAUDE_CODE_SESSION_ID)\n",
            ),
            Some(id) => match answers.session(id)? {
                Some(session) => Reply::json(&session),
                None => Reply::text(404, "No turns recorded for that session yet\n"),
            },
        },
        "/v1/sessions" => {
            let within = given("within").and_then(|seconds| seconds.parse().ok());
            Reply::json(&answers.sessions(within, whose()?.as_ref())?)
        }
        "/v1/limits" => Reply::json(&answers.all_limits()?),
        "/v1/limits/history" => {
            let bucket = given("bucket");
            Reply::json(&answers.limit_history(number("hours"), bucket, whose()?.as_ref())?)
        }
        "/v1/limits/cycles" => Reply::json(&answers.limit_cycles(whose()?.as_ref())?),
        "/v1/limits/forecast" => Reply::json(&answers.limit_forecasts(whose()?.as_ref())?),
        "/v1/limits/forecast/compare" => match given("window").filter(|it| !it.is_empty()) {
            None => Reply::text(400, "Pass ?window=<a window of /v1/limits>&account=<id>\n"),
            Some(window) => match answers.limit_forecast_compared(whose()?.as_ref(), window)? {
                Compare::One(answer) => Reply::json(&answer),
                Compare::NoSuchLimit => Reply::text(404, "No such limit in /v1/limits\n"),
                Compare::OfSeveral => Reply::text(
                    400,
                    "More than one account has that window: pass ?account=<id> too\n",
                ),
            },
        },
        "/v1/usage/daily" => Reply::json(&answers.daily(number("days"), whose()?.as_ref())?),
        "/v1/usage/models" => Reply::json(&answers.models(whose()?.as_ref())?),
        "/v1/usage/compared" => Reply::json(&answers.compared(whose()?.as_ref())?),
        "/v1/usage/forecast" => Reply::json(&answers.spend_forecast(whose()?.as_ref())?),
        "/v1/usage/forecast/month" => Reply::json(&answers.month_forecast(whose()?.as_ref())?),
        "/v1/settings" => Reply::json(&answers.settings()?),
        "/v1/projects" => Reply::json(&answers.projects(given("inside"))?),
        "/v1/collections" => Reply::json(&answers.collections()?),
        _ => Reply::text(404, "Not Found\n"),
    })
}

/// `a=1&b=2`. Of two with one name the last counts.
fn parameters(query: &str) -> HashMap<String, String> {
    pairs(query).into_iter().collect()
}

/// `a=1&b=2`, in that order.
pub(crate) fn pairs(query: &str) -> Vec<(String, String)> {
    let pairs = query
        .split('&')
        .map(|pair| pair.split_once('=').unwrap_or((pair, "")));
    let pairs = pairs.filter(|(name, _)| !name.is_empty());
    pairs
        .map(|(name, value)| (name.to_owned(), decoded(value)))
        .collect()
}

/// `%2F` is a slash. What is no such code stays as it is.
pub fn decoded(value: &str) -> String {
    let mut bytes = Vec::with_capacity(value.len());
    let mut rest = value.as_bytes();
    while let Some((first, after)) = rest.split_first() {
        let code = after
            .get(..2)
            .and_then(|code| std::str::from_utf8(code).ok());
        let code = code.filter(|code| code.bytes().all(|byte| byte.is_ascii_hexdigit()));
        let code = code.and_then(|code| u8::from_str_radix(code, 16).ok());
        match code.filter(|_| *first == b'%') {
            Some(byte) => {
                bytes.push(byte);
                rest = &after[2..];
            }
            None => {
                bytes.push(*first);
                rest = after;
            }
        }
    }
    String::from_utf8(bytes).unwrap_or_else(|_| value.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parameters_are_decoded_and_the_last_one_counts() {
        let of = |query| {
            let mut all: Vec<_> = parameters(query).into_iter().collect();
            all.sort();
            all
        };
        let pair = |name: &str, value: &str| (name.to_owned(), value.to_owned());
        assert_eq!(of(""), []);
        assert_eq!(
            of("a=1&b=x%2Fy%20z&a=2&&=3&c"),
            [pair("a", "2"), pair("b", "x/y z"), pair("c", "")]
        );
        assert_eq!(
            of("a=100%&b=%2&c=%zz&d=%ff"),
            [
                pair("a", "100%"),
                pair("b", "%2"),
                pair("c", "%zz"),
                pair("d", "%ff")
            ]
        );
    }
}
