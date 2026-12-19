//! The door for what agents send by themselves, as Claude Code does with OpenTelemetry.
//!
//! It has a port and a token of its own: the API's port is there only for who wants one,
//! and who may send here is not told anything. There is a door once [`Intake::make`] has
//! said which, and nothing else of Pacer needs it.
//!
//! A message can hold what a person wrote. It is read on the thread it came to, and the
//! facts in it go on to be stored. The message itself is kept, logged and repeated nowhere.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::net::{Ipv4Addr, TcpListener};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::thread;
use std::time::Duration;

use pacer_api::{Moment, Telemetry};
use pacer_ports::{Provider, PushSource, Secret};
use serde::{Deserialize, Serialize};

use crate::door::Door;
use crate::http::{self, Line, Refused, Request};
use crate::hub::Hub;
use crate::routes::Reply;
use crate::server::{Share, stand_at};

/// In the data folder. Its token is as good as what is in the folder, which is for the owner.
const FILE: &str = "telemetry.json";

/// What OTLP calls the way in for logs. Claude Code's events are logs.
const LOGS: &str = "/v1/logs";

/// The app's API has 7223 and OpenTelemetry's own collectors 4318.
const FIRST_PORT: u16 = 7224;
const PORTS: u16 = 100;

/// One message. Claude Code sends 33 kB for a short session, and a few hundred for a long
/// one that could not be sent for a while.
const LARGEST: usize = 4 * 1024 * 1024;
/// All that are being read at one time, and how many that can be.
const LARGEST_TOGETHER: usize = 16 * 1024 * 1024;
const MOST: usize = 32;

/// While there is no door, until it is tried again: setup can come at any time, and
/// another program can give up the port.
const AGAIN: Duration = Duration::from_secs(10);

/// Where agents send to, and what they have to show.
pub struct Intake {
    pub port: u16,
    pub token: Secret,
}

#[derive(Serialize, Deserialize)]
struct Saved {
    port: u16,
    token: String,
}

impl Intake {
    /// What was decided for this data folder, if anything was.
    pub fn read(folder: &Path) -> io::Result<Option<Self>> {
        let saved = match fs::read(folder.join(FILE)) {
            Ok(saved) => saved,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        // Without what serde says about it: it repeats what is there.
        let saved = serde_json::from_slice(&saved).ok();
        let saved = saved.filter(|it: &Saved| it.port > 0 && !it.token.is_empty());
        let Saved { port, token } = saved.ok_or(ErrorKind::InvalidData)?;
        Ok(Some(Self {
            port,
            token: Secret::new(token),
        }))
    }

    /// Decides on a free port and on `token`, unless that was done before: then it is as it
    /// was, as an agent's settings name both. A daemon opens the door within [`AGAIN`].
    pub fn make(folder: &Path, token: Secret) -> io::Result<Self> {
        if let Some(intake) = Self::read(folder)? {
            return Ok(intake);
        }
        let mut ports = FIRST_PORT..FIRST_PORT + PORTS;
        let is_free = |port: &u16| TcpListener::bind((Ipv4Addr::LOCALHOST, *port)).is_ok();
        let port = ports.find(is_free).ok_or(ErrorKind::AddrInUse)?;
        let saved = Saved {
            port,
            token: token.expose().to_owned(),
        };
        // Whole or not at all, and never for others to read.
        let (path, new) = (folder.join(FILE), folder.join("telemetry.new"));
        match fs::remove_file(&new) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&new)?;
        file.write_all(&serde_json::to_vec(&saved)?)?;
        file.sync_all()?;
        fs::rename(&new, &path)?;
        Ok(Self { port, token })
    }
}

/// Takes what is sent to the [`Intake`] of `folder`, on threads of its own, for as long as
/// the process runs. Until there is one, or while its port is taken, it waits for that.
pub fn take_telemetry(folder: &Path, agents: &[Provider], hub: &Arc<Hub>) -> io::Result<()> {
    let readers = agents.iter().flat_map(|agent| agent.pushed.iter().cloned());
    let letters = Arc::new(Letters {
        readers: readers.collect(),
        room: Arc::default(),
    });
    let (folder, hub) = (folder.to_owned(), Arc::clone(hub));
    let thread = thread::Builder::new().name("intake".to_owned());
    thread.spawn(move || {
        let Some(door) = wait_for_door(&folder, &hub) else {
            return;
        };
        letters.stand_at(door, &hub);
    })?;
    Ok(())
}

/// `None` when it is over before there is one.
fn wait_for_door(folder: &Path, hub: &Hub) -> Option<Door> {
    let mut said = None;
    while !hub.bell.is_stopping() {
        match open(folder) {
            Ok(Some((port, door))) => {
                say_open(hub, port);
                hub.say(&format!("Taking telemetry at http://127.0.0.1:{port}."));
                return Some(door);
            }
            Ok(None) => {}
            Err(why) if said.as_ref() == Some(&why) => {}
            Err(why) => {
                hub.say(&format!("{why} All else works without it."));
                said = Some(why);
            }
        }
        hub.bell.pause(AGAIN);
    }
    None
}

/// The door that was decided on, if one was, or why it cannot be had.
fn open(folder: &Path) -> Result<Option<(u16, Door)>, String> {
    let intake = Intake::read(folder).map_err(|error| {
        let file = folder.join(FILE);
        format!("{} cannot be read: {error}.", file.display())
    })?;
    let Some(Intake { port, token }) = intake else {
        return Ok(None);
    };
    let door = Door::port(port, Some(token)).map_err(|error| {
        format!("Port {port}, where telemetry would come, cannot be used: {error}.")
    })?;
    Ok(Some((port, door)))
}

fn say_open(hub: &Hub, port: u16) {
    hub.telemetry(|telemetry| {
        *telemetry = Some(Telemetry {
            port,
            last_received_at: None,
            refused: 0,
        });
    });
}

struct Letters {
    readers: Vec<Arc<dyn PushSource>>,
    /// How many bytes are being read at the moment.
    room: Arc<AtomicUsize>,
}

impl Letters {
    fn stand_at(self: Arc<Self>, door: Door, hub: &Arc<Hub>) {
        let serve = move |line: &mut dyn Line, door: &Door, hub: &Hub| self.serve(line, door, hub);
        stand_at(door, hub, &Arc::default(), MOST, &Arc::new(serve));
    }

    fn serve(&self, line: &mut dyn Line, door: &Door, hub: &Hub) -> io::Result<()> {
        let mut request = match http::read(line, hub.clock()) {
            Ok(request) => request,
            Err(refused) => {
                return refused
                    .reply()
                    .map_or(Ok(()), |reply| http::write(line, &reply));
            }
        };
        let refused = match self.take(line, door, hub, &mut request) {
            // An empty object is how OTLP says that nothing is wrong.
            Ok(()) => return http::write(line, &Reply::json(&BTreeMap::<(), ()>::new())),
            Err(Some(reply)) => reply,
            Err(None) => return Ok(()),
        };
        hub.telemetry(|telemetry| {
            if let Some(telemetry) = telemetry {
                telemetry.refused += 1;
            }
        });
        http::write(line, &refused)?;
        http::hear_out(line, hub.clock(), &request, LARGEST);
        Ok(())
    }

    /// Reads one message and hands on what is in it. An error is the answer to it, if
    /// anybody is there to hear one.
    fn take(
        &self,
        line: &mut dyn Line,
        door: &Door,
        hub: &Hub,
        request: &mut Request,
    ) -> Result<(), Option<Reply>> {
        // Nobody learns what is here, or has anything of theirs read, without the token.
        if let Some(refused) = door.refuse(request).or_else(|| door.unauthorized(request)) {
            return Err(Some(refused));
        }
        if request.target != LOGS {
            return Err(Some(Reply::text(404, "Not Found\n")));
        }
        if request.method != "POST" {
            return Err(Some(Reply {
                headers: &[("Allow", "POST")],
                ..Reply::text(405, "Method Not Allowed\n")
            }));
        }
        if !is_plain_json(request) {
            return Err(Some(Reply::text(415, "Send JSON, not compressed\n")));
        }
        let no = |refused: Refused| refused.reply();
        let length = request.length(LARGEST).map_err(no)?;
        let room = Share::take(&self.room, length, LARGEST_TOGETHER);
        let _room = room.ok_or_else(|| Some(Reply::not_yet()))?;
        let message = http::body(line, hub.clock(), request, length).map_err(no)?;

        let received = hub.clock().now();
        let mut facts = vec![];
        for reader in &self.readers {
            let read = reader.decode(&message, received);
            // Not why: that could repeat what is in it.
            let (read, _) = read.map_err(|_| Some(Reply::text(400, "Not OTLP in JSON\n")))?;
            facts.extend(read.into_iter().filter(|fact| fact.check().is_ok()));
        }
        // What other programs send, and what Claude Code says about anything else, is taken
        // without a word: a complaint would show in that program.
        if facts.is_empty() {
            return Ok(());
        }
        if !hub.bell.push(facts) {
            return Err(Some(Reply::not_yet()));
        }
        hub.telemetry(|telemetry| {
            if let Some(telemetry) = telemetry {
                telemetry.last_received_at = Some(Moment(received).to_string());
            }
        });
        Ok(())
    }
}

fn is_plain_json(request: &Request) -> bool {
    let kind = request.content_type.as_deref().unwrap_or_default();
    let kind = kind.split(';').next().unwrap_or_default().trim();
    let encoding = request.content_encoding.as_deref().unwrap_or("identity");
    kind.eq_ignore_ascii_case("application/json") && encoding.eq_ignore_ascii_case("identity")
}

#[cfg(test)]
mod tests;
