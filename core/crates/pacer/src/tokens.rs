//! `pacer tokens`: the tokens of Claude logins that the daemon asks for limits with. Listed,
//! added and taken away through the daemon: only it keeps them, and only it asks Anthropic.
//! A token is never printed, and comes in through the input alone.

use std::ffi::OsString;
use std::io::{self, IsTerminal, Read, Write};

use pacer_api::{Moment, TOKENS};
use pacer_domain::UtcMs;
use pacer_platform_native::SystemClock;
use pacer_ports::{Clock, Secret};
use serde::Serialize;
use serde_json::Value;
use zeroize::Zeroize;

use crate::Failure;
use crate::online::ago;
use crate::open::locations;

pub const HELP: &str = "\
pacer tokens [add | remove FINGERPRINT] [--json]: the tokens of Claude logins
that the daemon asks for limits with.

  (nothing)  each token by its fingerprint, with the account that it answered
             for, its plan, where it is from, what came of the last question
             with it and when it is asked with next. Never the token itself.
  add        one more, from the input and never from the command line, which
             every program here can see: `pacer tokens add < FILE`. Anthropic
             is asked once with it; Pacer keeps it only if that answered.
  remove     takes away one that Pacer keeps, by its fingerprint or the
             beginning of it.

Several tokens of one account take turns, so that the account is read more
often. A token from `claude setup-token` is for requests only: it cannot give
readings, and is not kept. Pacer keeps tokens where only you can read them: on
a Mac in an item of its own in the keychain, elsewhere in tokens.json in its
data folder. It never renews one.
";

#[derive(Debug, Clone, PartialEq, Eq)]
enum Task {
    Help,
    List,
    Add,
    Remove(String),
}

/// What to print.
pub fn run(words: Vec<OsString>) -> Result<String, Failure> {
    let (task, json) = read(words)?;
    let here = locations()?;
    let ask = |method: &str, path: &str, body: &str| {
        pacer_client::tokens(&here.data, method, path, body).ok_or_else(|| {
            Failure::no_answer(
                "No daemon answers, and only the daemon keeps tokens: `pacer daemon`, or \
                 `pacer setup` to have one always.",
            )
        })
    };
    let (status, body) = match &task {
        Task::Help => return Ok(HELP.to_owned()),
        Task::List => ask("GET", TOKENS, "")?,
        Task::Add => {
            let token = said()?;
            let sent = Sent {
                token: token.expose(),
            };
            let mut body = serde_json::to_string(&sent).unwrap_or_default();
            let answer = ask("POST", TOKENS, &body);
            body.zeroize();
            answer?
        }
        Task::Remove(fingerprint) => ask("DELETE", &format!("{TOKENS}/{fingerprint}"), "")?,
    };
    if !(200..300).contains(&status) {
        let why = body.trim();
        return Err(match status {
            400 | 404 | 409 | 422 => Failure::misused(why.to_owned()),
            _ => Failure::no_answer(why.to_owned()),
        });
    }
    let answer: Value = serde_json::from_str(&body)
        .map_err(|_| Failure::no_answer("The daemon's answer was not understood."))?;
    if json {
        return Ok(body.trim_end().to_owned() + "\n");
    }
    let now = SystemClock.now();
    Ok(match task {
        Task::Help | Task::List => list(&answer, now),
        Task::Add => {
            let row = line(&answer["token"], now);
            match answer["isKept"].as_bool() == Some(true) {
                true => format!("Kept, and asked with from now on:\n{row}"),
                false => format!(
                    "Anthropic answered. The daemon keeps it from its next look, within \
                     seconds:\n{row}"
                ),
            }
        }
        Task::Remove(_) => {
            let fingerprint = answer["fingerprint"].as_str().unwrap_or_default();
            format!("{fingerprint} was taken away, and is not asked with again.\n")
        }
    })
}

fn list(answer: &Value, now: UtcMs) -> String {
    let tokens = answer["tokens"].as_array().map_or(&[][..], Vec::as_slice);
    if tokens.is_empty() {
        return "The daemon asks with no token now. `pacer online` says where it looks for \
                them.\n"
            .to_owned();
    }
    let mut out = String::new();
    for token in tokens {
        out += &line(token, now);
    }
    if answer["canAdd"] == false {
        out += "Limits are not asked for now, so none is added (`pacer online`).\n";
    }
    out
}

/// One token, in two lines.
fn line(token: &Value, now: UtcMs) -> String {
    let text = |name: &str| token[name].as_str().unwrap_or_default().to_owned();
    let at = |name: &str| token[name].as_str().and_then(Moment::read).map(|it| it.0);
    let mut about = vec![text("source")];
    if let Some(plan) = token["plan"].as_str() {
        about.push(plan.to_owned());
    }
    about.push(match token["account"].as_str() {
        Some(account) => format!("account {account}"),
        None => "account not known yet".to_owned(),
    });
    if token["isKept"] == true {
        about.push("kept".to_owned());
    }
    let mut then = vec![];
    if let (Some(word), Some(last)) = (token["lastAnswer"].as_str(), at("lastAskedAt")) {
        then.push(format!(
            "{} {}",
            word.replace('-', " "),
            ago(now.0 - last.0)
        ));
    }
    then.push(match at("nextAskAt") {
        Some(next) if next.0 <= now.0 => "asked with next now".to_owned(),
        Some(next) => format!("asked with next in {}", in_time(next.0 - now.0)),
        None => "not asked with again".to_owned(),
    });
    format!(
        "  {}  {}\n      {}\n",
        text("fingerprint"),
        about.join(", "),
        then.join("; ")
    )
}

fn in_time(ms: i64) -> String {
    match ms / 1000 {
        ..60 => format!("{} s", (ms / 1000).max(1)),
        seconds => format!("{} min", seconds / 60),
    }
}

/// What goes to the daemon: of the token, which is not copied for it.
#[derive(Serialize)]
struct Sent<'a> {
    token: &'a str,
}

/// What is wrong with what was typed is said without it: it may be a token.
fn read(words: Vec<OsString>) -> Result<(Task, bool), Failure> {
    let mut json = false;
    let mut said = vec![];
    for word in words {
        match word.to_str() {
            Some("-h" | "--help") => return Ok((Task::Help, false)),
            Some("--json") => json = true,
            Some(word) => said.push(word.to_owned()),
            None => said.push(String::new()),
        }
    }
    let words: Vec<_> = said.iter().map(String::as_str).collect();
    let task = match words[..] {
        [] | ["list"] => Task::List,
        ["add"] => Task::Add,
        ["add", ..] => {
            return Err(Failure::misused(
                "`pacer tokens add` takes the token from the input, never from the command line, \
                 which every program on this computer can see and the shell keeps: \
                 `pacer tokens add < FILE`. Nothing was added.",
            ));
        }
        ["remove", fingerprint] if is_fingerprint(fingerprint) => {
            Task::Remove(fingerprint.to_ascii_lowercase())
        }
        ["remove", ..] => {
            return Err(Failure::misused(
                "`pacer tokens remove` takes a fingerprint, or the beginning of one: up to twelve \
                 hex digits, as `pacer tokens` shows them.",
            ));
        }
        _ => {
            return Err(Failure::misused(
                "`pacer tokens` takes nothing, `add` or `remove FINGERPRINT`, and `--json`.",
            ));
        }
    };
    Ok((task, json))
}

fn is_fingerprint(word: &str) -> bool {
    !word.is_empty() && word.len() <= 12 && word.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// More than any token has.
const LONGEST: u64 = 64 * 1024;

/// The token from the input. From a terminal it is not shown as it is typed, and kept
/// nowhere.
fn said() -> Result<Secret, Failure> {
    let mut said = String::new();
    let input = io::stdin();
    let read = if input.is_terminal() {
        let _ = write!(
            io::stderr(),
            "It goes to the daemon, and is not shown as you type it.\nToken: "
        );
        typed(&input).map(|typed| said = typed)
    } else {
        input
            .lock()
            .take(LONGEST)
            .read_to_string(&mut said)
            .map(drop)
    };
    let token = read.map(|()| Secret::new(said.trim().to_owned()));
    said.zeroize();
    let token =
        token.map_err(|error| Failure::no_answer(format!("The input cannot be read: {error}.")))?;
    let text = token.expose();
    if text.is_empty() || text.lines().count() > 1 {
        return Err(Failure::misused(
            "`pacer tokens add` takes one token, on one line of the input. Nothing was added.",
        ));
    }
    Ok(token)
}

#[cfg(unix)]
fn typed(input: &io::Stdin) -> io::Result<String> {
    use std::os::fd::AsFd;
    pacer_platform_native::terminal::unseen_line(input.as_fd(), &mut input.lock(), LONGEST)
}

/// Seen as it is typed, until Pacer is built for Windows.
#[cfg(not(unix))]
fn typed(input: &io::Stdin) -> io::Result<String> {
    let mut typed = String::new();
    input.lock().take(LONGEST).read_line(&mut typed)?;
    Ok(typed)
}

#[cfg(test)]
mod tests;
