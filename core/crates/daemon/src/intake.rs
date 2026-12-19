//! The door for what agents send by themselves, as Claude Code does with OpenTelemetry.
//!
//! It has a port and a token of its own: the API's port is there only for who wants one,
//! and who may send here is not told anything. There is a door while the data folder has an
//! [`Intake`] that says which, and nothing else of Pacer needs it.
//!
//! Claude Code waits for an answer when a session ends. So there is one at once, however far
//! behind everything else is: what is too much is thrown away and counted.
//!
//! A message can hold what a person wrote. It is read on the thread it came to, and the
//! facts in it go on to be stored. The message itself is kept, logged and repeated nowhere.

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use pacer_api::{Moment, Telemetry};
use pacer_ports::{Provider, PushSource, Secret};
use serde::{Deserialize, Serialize};

use crate::door::Door;
use crate::http::{self, Line, Refused, Request};
use crate::hub::Hub;
use crate::routes::Reply;
use crate::server::{House, Share, stand_at};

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

/// Until the folder is looked at again: setup can come at any time, and another program can
/// give up the port.
const AGAIN: Duration = if cfg!(test) {
    Duration::from_millis(50)
} else {
    Duration::from_secs(10)
};

/// Where agents send to, and what they have to show. The token is good for this and for
/// nothing else of Pacer's.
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

    /// One at a port that is free now. Each `user` of a computer begins to look at another
    /// one: they cannot see which port somebody has whose daemon does not run.
    pub fn find(user: u32, token: Secret) -> io::Result<Self> {
        let first = u16::try_from(user % u32::from(PORTS)).unwrap_or_default();
        let mut ports = (0..PORTS).map(|n| FIRST_PORT + (first + n) % PORTS);
        let port = ports.find(|port| is_free(*port));
        let port = port.ok_or(ErrorKind::AddrInUse)?;
        Ok(Self { port, token })
    }

    /// Decides on it. A daemon opens the door within [`AGAIN`].
    pub fn write(&self, folder: &Path) -> io::Result<()> {
        let saved = Saved {
            port: self.port,
            token: self.token.expose().to_owned(),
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
        fs::rename(&new, &path)
    }

    /// Takes it back. A daemon closes the door within [`AGAIN`].
    pub fn remove(folder: &Path) -> io::Result<()> {
        match fs::remove_file(folder.join(FILE)) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }
}

impl PartialEq for Intake {
    fn eq(&self, other: &Self) -> bool {
        (self.port, self.token.expose()) == (other.port, other.token.expose())
    }
}

impl Eq for Intake {}

impl fmt::Debug for Intake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Intake at {}", self.port)
    }
}

/// Whether nobody listens at this port of this computer.
pub fn is_free(port: u16) -> bool {
    TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok()
}

/// Takes what is sent to the [`Intake`] of `folder`, on threads of its own, for as long as
/// the process runs. While there is none, or its port is taken, it waits for that.
pub fn take_telemetry(folder: &Path, agents: &[Provider], hub: &Arc<Hub>) -> io::Result<()> {
    let readers = agents.iter().flat_map(|agent| agent.pushed.iter().cloned());
    let readers: Arc<[_]> = readers.collect();
    let (folder, hub) = (folder.to_owned(), Arc::clone(hub));
    let thread = thread::Builder::new().name("intake".to_owned());
    thread.spawn(move || {
        while let Some((intake, door)) = wait_for_door(&folder, &hub) {
            let letters = Letters::new(&readers);
            let Ok(closing) = letters.receive(door, &hub) else {
                hub.say("Telemetry is not taken in, as a thread cannot be started.");
                return;
            };
            say_open(&hub, intake.port);
            hub.say(&format!(
                "Taking telemetry at http://127.0.0.1:{}.",
                intake.port
            ));
            let is_there = || matches!(Intake::read(&folder), Ok(Some(now)) if now == intake);
            while is_there() && !hub.bell.is_stopping() {
                hub.bell.pause(AGAIN);
            }
            closing();
            // Whoever stands at the door waits for the next one, and this is it.
            let _ = TcpStream::connect((Ipv4Addr::LOCALHOST, intake.port));
            hub.telemetry(|telemetry| *telemetry = None);
        }
    })?;
    Ok(())
}

/// `None` when it is over before there is one.
fn wait_for_door(folder: &Path, hub: &Hub) -> Option<(Intake, Door)> {
    let mut said = None;
    while !hub.bell.is_stopping() {
        match open(folder) {
            Ok(Some(open)) => return Some(open),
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
fn open(folder: &Path) -> Result<Option<(Intake, Door)>, String> {
    let intake = Intake::read(folder).map_err(|error| {
        let file = folder.join(FILE);
        format!("{} cannot be read: {error}.", file.display())
    })?;
    let Some(intake) = intake else {
        return Ok(None);
    };
    let (port, token) = (intake.port, intake.token.expose());
    let door = Door::port(port, Some(Secret::new(token.to_owned()))).map_err(|error| {
        format!("Port {port}, where telemetry would come, cannot be used: {error}.")
    })?;
    Ok(Some((intake, door)))
}

fn say_open(hub: &Hub, port: u16) {
    hub.telemetry(|telemetry| {
        *telemetry = Some(Telemetry {
            port,
            last_received_at: None,
            refused: 0,
            dropped: 0,
        });
    });
}

struct Letters {
    readers: Arc<[Arc<dyn PushSource>]>,
    /// How many bytes are being read at the moment.
    room: Arc<AtomicUsize>,
}

impl Letters {
    fn new(readers: &Arc<[Arc<dyn PushSource>]>) -> Self {
        Self {
            readers: Arc::clone(readers),
            room: Arc::default(),
        }
    }

    /// Stands at `door` on a thread of its own. What comes back closes it behind the next
    /// one who comes.
    fn receive(self, door: Door, hub: &Arc<Hub>) -> io::Result<impl Fn() + use<>> {
        let house = Arc::new(House {
            serve: move |line: &mut dyn Line, door: &Door, hub: &Hub| self.serve(line, door, hub),
            most: MOST,
            full: |hub| {
                dropped(hub);
                taken()
            },
            open: Arc::default(),
            is_closing: AtomicBool::new(false),
        });
        let (inside, hub) = (Arc::clone(&house), Arc::clone(hub));
        let thread = thread::Builder::new().name("intake door".to_owned());
        thread.spawn(move || stand_at(door, &hub, &inside))?;
        Ok(move || house.is_closing.store(true, Ordering::Relaxed))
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
            Ok(()) => return http::write(line, &taken()),
            Err(Not::Wanted(reply)) => reply,
            Err(Not::Room) => {
                dropped(hub);
                http::write(line, &taken())?;
                http::hear_out(line, hub.clock(), &request, LARGEST);
                return Ok(());
            }
            Err(Not::There) => return Ok(()),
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

    /// Reads one message and hands on what is in it.
    fn take(
        &self,
        line: &mut dyn Line,
        door: &Door,
        hub: &Hub,
        request: &mut Request,
    ) -> Result<(), Not> {
        // Nobody learns what is here, or has anything of theirs read, without the token.
        if let Some(refused) = door.refuse(request).or_else(|| door.unauthorized(request)) {
            return Err(Not::Wanted(refused));
        }
        if request.target != LOGS {
            return Err(Not::Wanted(Reply::text(404, "Not Found\n")));
        }
        if request.method != "POST" {
            return Err(Not::Wanted(Reply {
                headers: &[("Allow", "POST")],
                ..Reply::text(405, "Method Not Allowed\n")
            }));
        }
        if !is_plain_json(request) {
            let reply = Reply::text(415, "Send JSON, not compressed\n");
            return Err(Not::Wanted(reply));
        }
        let no = |refused: Refused| refused.reply().map_or(Not::There, Not::Wanted);
        let length = request.length(LARGEST).map_err(no)?;
        let room = Share::take(&self.room, length, LARGEST_TOGETHER);
        let _room = room.ok_or(Not::Room)?;
        let message = http::body(line, hub.clock(), request, length).map_err(no)?;

        let received = hub.clock().now();
        let mut facts = vec![];
        for reader in self.readers.iter() {
            let read = reader.decode(&message, received);
            // Not why: that could repeat what is in it.
            let (read, _) =
                read.map_err(|_| Not::Wanted(Reply::text(400, "Not OTLP in JSON\n")))?;
            facts.extend(read.into_iter().filter(|fact| fact.check().is_ok()));
        }
        // What other programs send, and what Claude Code says about anything else, is taken
        // without a word: a complaint would show in that program.
        if facts.is_empty() {
            return Ok(());
        }
        if !hub.bell.push(facts) {
            return Err(Not::Room);
        }
        hub.telemetry(|telemetry| {
            if let Some(telemetry) = telemetry {
                telemetry.last_received_at = Some(Moment(received).to_string());
            }
        });
        Ok(())
    }
}

/// Why a message was not taken.
enum Not {
    /// With what its sender is told.
    Wanted(Reply),
    Room,
    /// Its sender went away.
    There,
}

/// An empty object is how OTLP says that nothing is wrong.
fn taken() -> Reply {
    Reply::json(&BTreeMap::<(), ()>::new())
}

fn dropped(hub: &Hub) {
    hub.telemetry(|telemetry| {
        if let Some(telemetry) = telemetry {
            telemetry.dropped += 1;
        }
    });
}

fn is_plain_json(request: &Request) -> bool {
    let kind = request.content_type.as_deref().unwrap_or_default();
    let kind = kind.split(';').next().unwrap_or_default().trim();
    let encoding = request.content_encoding.as_deref().unwrap_or("identity");
    kind.eq_ignore_ascii_case("application/json") && encoding.eq_ignore_ascii_case("identity")
}

#[cfg(test)]
mod tests;
