//! What `pacer config` has for the API's port beside the setting: how it stands with it, and
//! its token, which is in no setting.

use std::io::{self, IsTerminal, Read, Write};

use pacer_api::{ApiToken, Port, SCHEMA_VERSION, Setting, to_json};
use pacer_daemon::{TokenFile, fitting};
use pacer_domain::settings::{ApiPort, SettingValue};
use pacer_platform_native::{files, process};
use serde_json::Value;

use crate::Failure;
use crate::open::Pacer;
use crate::setup::Here;

/// It is theirs to say whether that is wanted, so it is said and nothing more.
pub const EXPOSED: &str = "Without a token, whoever can reach that address can read what you \
    used, when, in which projects and with which accounts.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Token {
    Look,
    Set,
    Make,
    Remove,
}

/// The port that `value` turns on.
pub fn wanted(value: Option<&Value>) -> Option<ApiPort> {
    let wanted = ApiPort::read(value?).ok();
    wanted.filter(|wanted| wanted.on)
}

/// How it stands with the port of `value`. The daemon knows.
pub fn port(pacer: &Pacer, value: Option<&Value>) -> Port {
    let trouble = match pacer_client::any_daemon(&pacer.data) {
        Some(about) => match about.port {
            Some(port) => return port,
            None => "The daemon is of another version, which has no port to set.",
        },
        None => "The daemon does not run, and nothing else answers there.",
    };
    Port {
        at: None,
        trouble: wanted(value).map(|_| trouble.to_owned()),
        asks_for_token: TokenFile::of(&pacer.data).is_asked_for(),
    }
}

/// What to say below the setting.
pub fn notes(setting: &Setting) -> Vec<String> {
    let (Some(port), Some(wanted)) = (&setting.port, wanted(setting.value.as_ref())) else {
        return vec![];
    };
    let how = match (&port.trouble, &port.at) {
        (Some(trouble), _) => trouble.clone(),
        (None, Some(at)) => format!("It answers at {at}."),
        (None, None) => "It is about to be opened.".to_owned(),
    };
    let who = if port.asks_for_token {
        Some("Whoever asks there has to have the token: see `pacer config token`.".to_owned())
    } else if !wanted.is_for_this_computer() {
        Some(format!("{EXPOSED} `pacer config token make` makes one."))
    } else {
        None
    };
    [how].into_iter().chain(who).collect()
}

/// What to print of the token, which is not in it.
pub fn token(task: Token, json: bool) -> Result<String, Failure> {
    let here = Here::find()?;
    let file = TokenFile::of(&here.data);
    let path = here.short(&file.path());
    let cannot =
        |error: io::Error| Failure::no_answer(format!("{path} cannot be changed: {error}."));
    let put = |token: &str| {
        files::make_folder(&here.data)?;
        file.write(token)
    };
    match task {
        Token::Look => {}
        Token::Set => {
            let said = said(&path)?;
            let token = fitting(&said)
                .map_err(|why| Failure::misused(format!("Nothing was changed: it {why}.")))?;
            put(token).map_err(cannot)?;
        }
        Token::Make => {
            let chance = process::random().map_err(cannot)?;
            let token: String = chance.iter().map(|byte| format!("{byte:02x}")).collect();
            put(&token).map_err(cannot)?;
        }
        Token::Remove => file.remove().map_err(cannot)?,
    }
    let now = file.read();
    if json {
        return Ok(to_json(&ApiToken {
            schema_version: SCHEMA_VERSION,
            is_set: !matches!(now, Ok(None)),
        }) + "\n");
    }
    Ok(match now {
        Ok(None) => "There is no token. Whoever can reach the API's port is answered.\n".to_owned(),
        Ok(Some(_)) => format!(
            "There is a token, in {path}, which only you can read.\nAt the API's port programs \
             have to send it as the header `Authorization: Bearer …`.\n"
        ),
        Err(why) => format!("{why}\n"),
    })
}

/// The token from the input, and not from the command line: that is seen by every program of
/// this computer, and kept by the shell.
fn said(path: &str) -> Result<String, Failure> {
    let mut said = String::new();
    let input = io::stdin();
    let read = if input.is_terminal() {
        let _ = write!(
            io::stderr(),
            "It goes to {path}, and is seen here as you type it.\nToken: "
        );
        input.read_line(&mut said)
    } else {
        // More than any token has.
        input.lock().take(64 * 1024).read_to_string(&mut said)
    };
    read.map_err(|error| Failure::no_answer(format!("The input cannot be read: {error}.")))?;
    Ok(said)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn said_of(value: Value, port: Port) -> Vec<String> {
        notes(&Setting {
            name: "api.port",
            about: vec![],
            here: true,
            value: Some(value),
            said_at: None,
            problem: None,
            port: Some(port),
        })
    }

    #[test]
    fn an_address_that_others_reach_is_said_to_be_one_and_nothing_is_refused() {
        let open = |asks_for_token| Port {
            at: Some("http://there:1".to_owned()),
            trouble: None,
            asks_for_token,
        };
        let there = json!({ "address": "100.64.0.7", "port": 1 });
        let said = said_of(there.clone(), open(false));
        assert_eq!(said.len(), 2);
        assert!(said[1].starts_with(EXPOSED));
        assert!(!said_of(there, open(true)).concat().contains(EXPOSED));
        assert_eq!(said_of(json!({}), open(false)).len(), 1);
        let off = json!({ "on": false, "address": "0.0.0.0" });
        assert_eq!(said_of(off, Port::default()).len(), 0);
    }
}
