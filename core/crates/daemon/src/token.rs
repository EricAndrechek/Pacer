//! The token of the API's port, if the person made one. It is in a file of its own in the
//! data folder and nowhere else: what is in the store is copied, exported and shown.
//!
//! Whether there is one is theirs to say. Without one whoever gets to the port is answered.
//! `pacer setup --remove` leaves it, as it leaves the setting: the next daemon would open the
//! port for everybody.

use std::fs::File;
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};

use pacer_api::{ApiToken, SCHEMA_VERSION, TOKEN};
use pacer_ports::Secret;
use serde_json::Value;

use crate::http::{self, Line, Request};
use crate::hub::Hub;
use crate::own;
use crate::routes::Reply;

const FILE: &str = "api-token";

/// More than any program sends in a header.
const LONGEST: usize = 4096;

/// Where it is. It is read for every request that comes to the port, which takes some
/// microseconds, so one that was changed by hand counts from the next request on.
#[derive(Debug, Clone)]
pub struct TokenFile {
    folder: PathBuf,
}

impl TokenFile {
    pub fn of(folder: &Path) -> Self {
        Self {
            folder: folder.to_owned(),
        }
    }

    pub fn path(&self) -> PathBuf {
        self.folder.join(FILE)
    }

    /// `None` where nobody made one. One that is there and cannot be used is no such case: it
    /// was made to keep others out, and the sentence says what is wrong with it.
    pub fn read(&self) -> Result<Option<Secret>, String> {
        let wrong = |why: &dyn std::fmt::Display| {
            Err(format!(
                "The token of the API, {FILE} in Pacer's data folder, {why}, so nobody is let in \
                 at the port."
            ))
        };
        let file = match File::open(self.path()) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return wrong(&format!("cannot be read ({error})")),
        };
        close_to_others(&file);
        let mut text = String::new();
        let most = LONGEST as u64 + 2; // and the end of the line
        if let Err(error) = file.take(most).read_to_string(&mut text) {
            return wrong(&format!("cannot be read ({error})"));
        }
        match fitting(&text) {
            Ok(token) => Ok(Some(Secret::new(token.to_owned()))),
            Err(why) => wrong(&why),
        }
    }

    /// Whether who comes to the port has to have one.
    pub fn is_asked_for(&self) -> bool {
        !matches!(self.read(), Ok(None))
    }

    /// `token` has to be [`fitting`].
    pub fn write(&self, token: &str) -> io::Result<()> {
        own::put(&self.folder, FILE, token.as_bytes())
    }

    pub fn remove(&self) -> io::Result<()> {
        own::remove_if_there(&self.path())
    }
}

/// What can be sent of `said` in a header, or what is wrong with it, which repeats nothing.
pub fn fitting(said: &str) -> Result<&str, &'static str> {
    let token = said.trim();
    if token.is_empty() {
        Err("is empty")
    } else if token.contains(char::is_control) {
        Err("is more than one line, or has signs in it that cannot be sent")
    } else if token.len() > LONGEST {
        Err("is longer than 4096 bytes")
    } else {
        Ok(token)
    }
}

/// One that the person wrote with an editor can be read by whom their umask lets. Nobody else
/// gets into the data folder, so where it cannot be changed, as with a secret that a container
/// is given, it does as it is.
fn close_to_others(file: &File) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let mode = file.metadata().map(|found| found.permissions().mode());
        if mode.is_ok_and(|mode| mode & 0o077 != 0) {
            let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
        }
    }
    #[cfg(not(unix))]
    let _ = file;
}

/// Does at [`TOKEN`] what `request` asks for, and says whether there is one then.
pub fn answer(line: &mut dyn Line, hub: &Hub, request: &mut Request) -> Reply {
    done(line, hub, request).unwrap_or_else(|refused| refused)
}

fn done(line: &mut dyn Line, hub: &Hub, request: &mut Request) -> Result<Reply, Reply> {
    let file = hub.token();
    let changed = match request.method.as_str() {
        "PUT" => Some(file.write(&sent(line, hub, request)?)),
        "DELETE" => Some(file.remove()),
        _ => None,
    };
    if let Some(Err(error)) = &changed {
        hub.say(&format!("The token of the API was not changed: {error}."));
        return Err(Reply {
            body: "The token was not changed: its file cannot be written now\n".to_owned(),
            ..Reply::not_now()
        });
    }
    if changed.is_some() {
        hub.port_changed();
    }
    Ok(Reply::json(&ApiToken {
        schema_version: SCHEMA_VERSION,
        is_set: file.is_asked_for(),
    }))
}

/// The token in the body. What is wrong with it is said without any of it.
fn sent(line: &mut dyn Line, hub: &Hub, request: &mut Request) -> Result<String, Reply> {
    let refused = |why: http::Refused| why.reply().unwrap_or_else(Reply::not_yet);
    let length = request.length(2 * LONGEST).map_err(refused)?;
    let body = http::body(line, hub.clock(), request, length).map_err(refused)?;
    let body: Option<Value> = serde_json::from_slice(&body).ok();
    let token = body.as_ref().and_then(|it| it.get("token")?.as_str());
    let token = token.ok_or_else(|| {
        let says = format!("PUT {TOKEN} takes {{\"token\": \"…\"}}\n");
        Reply::text(400, says)
    })?;
    let token = fitting(token).map_err(|why| Reply::text(400, format!("The token {why}\n")))?;
    Ok(token.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_is_one_line_that_a_header_can_have() {
        assert_eq!(fitting(" acme-1 \n"), Ok("acme-1"));
        assert_eq!(fitting("two words"), Ok("two words"));
        let long = "a".repeat(LONGEST + 1);
        for wrong in ["", " \n", "a\nb", "a\u{0}", &long] {
            let why = fitting(wrong).unwrap_err();
            assert!(wrong.trim().is_empty() || !why.contains(wrong));
        }
    }
}
